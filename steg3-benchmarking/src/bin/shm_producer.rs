//! Producer för zero-copy-mätningen. Skapar det delade minnet och två
//! semaforer EN gång, kör sedan `iterations + 1` varv (varv 0 är en
//! ouppvärmd warm-up som inte mäts - den värmer upp sidtabeller/fysiska
//! sidor för det färska mmap-blocket så page faults inte snedvrider de
//! riktiga mätningarna, särskilt viktigt vid stora payloads med få varv).
//! Varje mätt varv: skriv data -> sem_post (redo) -> sem_wait (ack), med
//! en absolut timeout på väntan (se `sem_wait_with_timeout`). Med ett
//! tredje argument `spin` görs samma handslag i stället via två räknare
//! först i det delade minnet, utan syscalls (se `SyncMode`).
//!
//! Skriver "READY" till stdout när uppsättningen är klar, och skriver
//! sedan ut alla uppmätta varv när loopen är klar, ett per rad: hela
//! varvets tid och skrivloopens tid inom det, i nanosekunder
//! (`<total> <skriv>`) - benchmark-orkestratorn läser båda delarna.

use aegis_benchmarking::{
    expected_value, parse_shm_args, sem_wait_with_timeout, spin_wait, SyncMode, SEM_ACK_NAME,
    SEM_READY_NAME, SEM_TIMEOUT_SECS, SHM_NAME, SPIN_ACK_OFFSET, SPIN_DATA_OFFSET,
    SPIN_READY_OFFSET,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::ffi::CString;
use std::io::{self, Write};
use std::ptr;
use std::time::{Duration, Instant};

fn main() -> io::Result<()> {
    let (array_len, iterations, mode) = parse_shm_args();
    let shm_size =
        aegis_benchmarking::shm_size(array_len, mode).expect("kontrollerat i parse_shm_args");

    let shm_name = CString::new(SHM_NAME).unwrap();
    let sem_ready_name = CString::new(SEM_READY_NAME).unwrap();
    let sem_ack_name = CString::new(SEM_ACK_NAME).unwrap();

    // Ingen O_EXCL och ingen unlink-vid-start här: se flock-låset nedan,
    // som är den faktiska mekanismen för att avgöra "kör en annan Producer
    // redan?" kontra "detta är en återanvänd resurs efter en krasch?".
    let fd = unsafe { libc::shm_open(shm_name.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o600) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }

    // Exklusivt, icke-blockerande lås på shm-filbeskrivaren. Upptäcker om
    // en annan Producer-instans redan äger resursen istället för att (som
    // tidigare) tyst unlink:a och återskapa dess namnrymd under den.
    // Kärnan släpper låset automatiskt om innehavaren dör - av vilken
    // anledning som helst, inklusive SIGKILL - så återhämtning efter en
    // krasch kräver ingen separat unlink-vid-start-logik.
    if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
            eprintln!(
                "[Producer] En annan Producer-instans kör redan (kunde inte låsa delat minne). Avbryter."
            );
        }
        return Err(err);
    }

    // posix_fallocate allokerar blocken direkt och felar med ENOSPC om
    // /dev/shm inte räcker till. ftruncate deklarerar bara storleken, så
    // felet dyker i stället upp som SIGBUS vid första skrivningen bortom
    // kapaciteten - t.ex. i en container med standardstorleken 64 MB, där
    // en 100 MB-payload annars dödar processen utan förklaring.
    // (Returnerar errno direkt i stället för att sätta errno.)
    let rc = unsafe { libc::posix_fallocate(fd, 0, shm_size as libc::off_t) };
    if rc != 0 {
        let err = io::Error::from_raw_os_error(rc);
        if rc == libc::ENOSPC {
            eprintln!(
                "[Producer] Inte plats för {} bytes i /dev/shm. Öka den (docker: --shm-size=1g) eller kör med --ipc=host.",
                shm_size
            );
        }
        unsafe {
            libc::shm_unlink(shm_name.as_ptr());
            libc::close(fd);
        }
        return Err(err);
    }

    let addr = unsafe {
        libc::mmap(
            ptr::null_mut(),
            shm_size,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    if addr == libc::MAP_FAILED {
        let err = io::Error::last_os_error();
        unsafe {
            libc::shm_unlink(shm_name.as_ptr());
            libc::close(fd);
        }
        return Err(err);
    }
    // OBS: fd hålls öppen (till skillnad från tidigare, då den stängdes
    // direkt efter mmap) - flock-låset är knutet till open file
    // description, och skulle annars släppas i förtid.

    // Nu skyddade av flock-låset: säkert att unlink:a och återskapa
    // semaforerna utan att en annan Producer-instans kan störa oss.
    unsafe {
        libc::sem_unlink(sem_ready_name.as_ptr());
        libc::sem_unlink(sem_ack_name.as_ptr());
    }
    let open_semaphore = |name: &CString| match mode {
        SyncMode::Semaphore => unsafe {
            libc::sem_open(name.as_ptr(), libc::O_CREAT | libc::O_EXCL, 0o600u32, 0u32)
        },
        SyncMode::Spin => ptr::null_mut(),
    };
    let sem_ready = open_semaphore(&sem_ready_name);
    let sem_ack = open_semaphore(&sem_ack_name);
    let res = ShmResources {
        fd,
        addr,
        shm_size,
        sem_ready,
        sem_ack,
        shm_name: &shm_name,
        sem_ready_name: &sem_ready_name,
        sem_ack_name: &sem_ack_name,
    };

    if mode == SyncMode::Semaphore && (sem_ready.is_null() || sem_ack.is_null()) {
        let err = io::Error::last_os_error();
        cleanup(&res);
        return Err(err);
    }

    let base = addr as *mut u8;
    // Räknarna nollställs innan READY: efter en krasch kan /dev/shm ha
    // kvar en tidigare körnings värden, och Consumer får inte läsa dem som
    // "data redo".
    let counters = match mode {
        SyncMode::Spin => unsafe {
            let ready = &*(base.add(SPIN_READY_OFFSET) as *const AtomicU64);
            let ack = &*(base.add(SPIN_ACK_OFFSET) as *const AtomicU64);
            ready.store(0, Ordering::Release);
            ack.store(0, Ordering::Release);
            Some((ready, ack))
        },
        SyncMode::Semaphore => None,
    };
    let data_offset = match mode {
        SyncMode::Spin => SPIN_DATA_OFFSET,
        SyncMode::Semaphore => 0,
    };
    let shared =
        unsafe { std::slice::from_raw_parts_mut(base.add(data_offset) as *mut f64, array_len) };
    let spin_timeout = Duration::from_secs(SEM_TIMEOUT_SECS as u64);

    println!("READY");
    io::stdout().flush()?;

    let mut latencies = Vec::with_capacity(iterations);
    for i in 0..=iterations {
        let start = Instant::now();

        for (j, slot) in shared.iter_mut().enumerate() {
            *slot = expected_value(j);
        }
        let write_elapsed = start.elapsed();

        let handshake = match counters {
            Some((ready, ack)) => {
                let round = i as u64 + 1;
                ready.store(round, Ordering::Release);
                spin_wait(ack, round, spin_timeout, "Consumer")
            }
            None => {
                if unsafe { libc::sem_post(sem_ready) } != 0 {
                    Err(io::Error::last_os_error())
                } else {
                    unsafe { sem_wait_with_timeout(sem_ack, "Consumer") }
                }
            }
        };
        if let Err(err) = handshake {
            eprintln!("[Producer] {}", err);
            cleanup(&res);
            return Err(err);
        }

        if i > 0 {
            latencies.push((start.elapsed(), write_elapsed));
        }
    }

    cleanup(&res);

    let mut out = io::stdout().lock();
    for (total, write) in &latencies {
        writeln!(out, "{} {}", total.as_nanos(), write.as_nanos())?;
    }

    Ok(())
}

struct ShmResources<'a> {
    fd: libc::c_int,
    addr: *mut libc::c_void,
    shm_size: usize,
    sem_ready: *mut libc::sem_t,
    sem_ack: *mut libc::sem_t,
    shm_name: &'a CString,
    sem_ready_name: &'a CString,
    sem_ack_name: &'a CString,
}

fn cleanup(res: &ShmResources) {
    unsafe {
        libc::munmap(res.addr, res.shm_size);
        if !res.sem_ready.is_null() {
            libc::sem_close(res.sem_ready);
        }
        if !res.sem_ack.is_null() {
            libc::sem_close(res.sem_ack);
        }
        libc::sem_unlink(res.sem_ready_name.as_ptr());
        libc::sem_unlink(res.sem_ack_name.as_ptr());
        libc::shm_unlink(res.shm_name.as_ptr());
        // close() släpper flock-låset automatiskt.
        libc::close(res.fd);
    }
}
