//! Consumer för zero-copy-mätningen. Ansluter till det redan skapade
//! delade minnet och kör `iterations + 1` varv (varv 0 är Producers
//! ouppvärmda warm-up - Consumer deltar i samma antal handslag men bryr
//! sig inte om vilket varv det är): vänta på data (sem_wait, med
//! timeout), validera första/sista värdet, skicka kvittens (sem_post).
//! I spinläget görs väntan och kvittens via räknarna i det delade minnet.

use aegis_benchmarking::{
    expected_value, parse_shm_args, sem_wait_with_timeout, spin_wait, SyncMode, SEM_ACK_NAME,
    SEM_READY_NAME, SEM_TIMEOUT_SECS, SHM_NAME, SPIN_ACK_OFFSET, SPIN_DATA_OFFSET,
    SPIN_READY_OFFSET,
};
use std::ffi::CString;
use std::io;
use std::ptr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

fn main() -> io::Result<()> {
    let (array_len, iterations, mode) = parse_shm_args();
    let shm_size =
        aegis_benchmarking::shm_size(array_len, mode).expect("kontrollerat i parse_shm_args");
    // Spinläget kvitterar genom att skriva i det delade minnet; semaforläget
    // behåller den skrivskyddade mappningen.
    let (open_flags, protection) = match mode {
        SyncMode::Spin => (libc::O_RDWR, libc::PROT_READ | libc::PROT_WRITE),
        SyncMode::Semaphore => (libc::O_RDONLY, libc::PROT_READ),
    };

    let shm_name = CString::new(SHM_NAME).unwrap();
    let sem_ready_name = CString::new(SEM_READY_NAME).unwrap();
    let sem_ack_name = CString::new(SEM_ACK_NAME).unwrap();

    let fd = unsafe { libc::shm_open(shm_name.as_ptr(), open_flags, 0) };
    if fd < 0 {
        eprintln!("[shm_consumer] Kunde inte öppna delat minne. Har Producer startats först?");
        return Err(io::Error::last_os_error());
    }

    // Verifiera den FAKTISKA storleken Producer allokerade innan mmap:
    // om denna Consumer startades med ett annat array_len än Producer
    // (t.ex. vid manuell körning med felmatchade argument) ger en blind
    // mmap + åtkomst ett Bus error (SIGBUS) istället för ett rent fel.
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(err);
    }
    let actual_size = stat.st_size as usize;
    if actual_size != shm_size {
        unsafe { libc::close(fd) };
        eprintln!(
            "[shm_consumer] Storleksmissmatch: Producer allokerade {} bytes, denna Consumer förväntar sig {} bytes (array_len={}, {:?}). Kontrollera att Producer och Consumer startas med samma array_len och synkläge.",
            actual_size, shm_size, array_len, mode
        );
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "shm-storlek matchar inte array_len",
        ));
    }

    let addr = unsafe {
        libc::mmap(
            ptr::null_mut(),
            shm_size,
            protection,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    unsafe { libc::close(fd) };
    if addr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }

    let (sem_ready, sem_ack) = match mode {
        SyncMode::Semaphore => unsafe {
            (
                libc::sem_open(sem_ready_name.as_ptr(), 0),
                libc::sem_open(sem_ack_name.as_ptr(), 0),
            )
        },
        SyncMode::Spin => (ptr::null_mut(), ptr::null_mut()),
    };
    let release = || unsafe {
        if !sem_ready.is_null() {
            libc::sem_close(sem_ready);
        }
        if !sem_ack.is_null() {
            libc::sem_close(sem_ack);
        }
        libc::munmap(addr, shm_size);
    };
    if mode == SyncMode::Semaphore && (sem_ready.is_null() || sem_ack.is_null()) {
        let err = io::Error::last_os_error();
        release();
        return Err(err);
    }

    let base = addr as *const u8;
    let counters = match mode {
        SyncMode::Spin => unsafe {
            Some((
                &*(base.add(SPIN_READY_OFFSET) as *const AtomicU64),
                &*(base.add(SPIN_ACK_OFFSET) as *const AtomicU64),
            ))
        },
        SyncMode::Semaphore => None,
    };
    let data_offset = match mode {
        SyncMode::Spin => SPIN_DATA_OFFSET,
        SyncMode::Semaphore => 0,
    };
    let shared =
        unsafe { std::slice::from_raw_parts(base.add(data_offset) as *const f64, array_len) };
    let spin_timeout = Duration::from_secs(SEM_TIMEOUT_SECS as u64);
    let mut mismatches = 0u32;

    for round in 1..=(iterations as u64 + 1) {
        let wait = match counters {
            Some((ready, _)) => spin_wait(ready, round, spin_timeout, "Producer"),
            None => unsafe { sem_wait_with_timeout(sem_ready, "Producer") },
        };
        if let Err(err) = wait {
            eprintln!("[shm_consumer] {}", err);
            release();
            return Err(err);
        }

        if shared[0] != expected_value(0) || shared[array_len - 1] != expected_value(array_len - 1)
        {
            mismatches += 1;
        }

        match counters {
            Some((_, ack)) => ack.store(round, Ordering::Release),
            None => unsafe {
                libc::sem_post(sem_ack);
            },
        }
    }

    release();

    // Ett mätvärde från en körning där datan inte kom fram korrekt är
    // värdelöst - felet måste slå igenom som exit-kod, annars accepterar
    // orkestratorn tyst siffror från en trasig överföring.
    if mismatches > 0 {
        eprintln!(
            "[shm_consumer] {} av {} varv hade valideringsfel - datan kom inte fram korrekt.",
            mismatches,
            iterations + 1
        );
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "validering misslyckades",
        ));
    }

    Ok(())
}
