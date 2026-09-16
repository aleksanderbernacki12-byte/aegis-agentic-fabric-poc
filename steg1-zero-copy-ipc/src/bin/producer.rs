//! Process A (Producer): skapar ett POSIX-delat minnesblock, skriver
//! 100 000 flyttal till det och signalerar via en namngiven semafor
//! när datan är redo att läsas av Consumer.

use aegis_shm_poc::{SharedData, ARRAY_LEN, SEM_NAME, SHM_NAME, SHM_SIZE};
use std::ffi::CString;
use std::io;
use std::ptr;

fn main() -> io::Result<()> {
    let shm_name = CString::new(SHM_NAME).expect("SHM_NAME innehåller en ogiltig nolbyte");
    let sem_name = CString::new(SEM_NAME).expect("SEM_NAME innehåller en ogiltig nolbyte");

    // Ingen O_EXCL och ingen unlink-vid-start: flock-låset nedan avgör om
    // en annan Producer-instans redan äger resursen, istället för att tyst
    // unlink:a och återskapa dess namnrymd under den (vilket tidigare
    // kunde få en redan körande Producer/Consumer-session att bli
    // oåtkomlig utan felmeddelande).
    let fd = unsafe { libc::shm_open(shm_name.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o600) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }

    // Exklusivt, icke-blockerande lås på shm-filbeskrivaren. Kärnan
    // släpper det automatiskt om innehavaren dör - av vilken anledning
    // som helst, inklusive SIGKILL - så återhämtning efter en krasch
    // kräver ingen separat unlink-vid-start-logik.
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

    // Storleken måste anges explicit innan blocket kan mappas in.
    // posix_fallocate (inte ftruncate) allokerar blocken direkt och felar
    // med ENOSPC om /dev/shm inte räcker - annars dyker felet upp som
    // SIGBUS först vid skrivningen. Returnerar errno direkt.
    let rc = unsafe { libc::posix_fallocate(fd, 0, SHM_SIZE as libc::off_t) };
    if rc != 0 {
        let err = io::Error::from_raw_os_error(rc);
        if rc == libc::ENOSPC {
            eprintln!(
                "[Producer] Inte plats för {} bytes i /dev/shm. Öka den (docker: --shm-size=1g) eller kör med --ipc=host.",
                SHM_SIZE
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
            SHM_SIZE,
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
    // fd hålls öppen (till skillnad från tidigare): flock-låset är knutet
    // till open file description och skulle annars släppas i förtid.

    // Nu skyddade av flock-låset: säkert att unlink:a och återskapa
    // semaforen utan att en annan Producer-instans kan störa oss.
    unsafe { libc::sem_unlink(sem_name.as_ptr()) };
    let sem = unsafe {
        libc::sem_open(
            sem_name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL,
            0o600u32,
            0u32,
        )
    };
    if sem.is_null() {
        let err = io::Error::last_os_error();
        unsafe {
            libc::munmap(addr, SHM_SIZE);
            libc::shm_unlink(shm_name.as_ptr());
            libc::close(fd);
        }
        return Err(err);
    }

    let shared = unsafe { &mut *(addr as *mut SharedData) };

    println!("[Producer] Skriver {} flyttal till delat minne...", ARRAY_LEN);
    for i in 0..ARRAY_LEN {
        shared.values[i] = i as f64 * 1.5;
    }
    println!(
        "[Producer] Klart. Första värdet={}, sista värdet={}",
        shared.values[0],
        shared.values[ARRAY_LEN - 1]
    );

    // sem_post etablerar (per POSIX) en happens-before-relation gentemot
    // motsvarande sem_wait i Consumer. Alla skrivningar ovan är därför
    // garanterat synliga för Consumer så fort den vaknar ur sem_wait -
    // ingen ytterligare synkronisering krävs.
    if unsafe { libc::sem_post(sem) } != 0 {
        let err = io::Error::last_os_error();
        cleanup(fd, addr, sem, &shm_name, &sem_name);
        return Err(err);
    }
    println!("[Producer] Signal skickad till Consumer (sem_post).");

    println!("[Producer] Tryck Enter när Consumer är klar, för att städa upp det delade minnet.");
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;

    cleanup(fd, addr, sem, &shm_name, &sem_name);
    println!("[Producer] Delat minne och semafor borttagna.");

    Ok(())
}

fn cleanup(
    fd: libc::c_int,
    addr: *mut libc::c_void,
    sem: *mut libc::sem_t,
    shm_name: &CString,
    sem_name: &CString,
) {
    unsafe {
        libc::munmap(addr, SHM_SIZE);
        libc::sem_close(sem);
        libc::sem_unlink(sem_name.as_ptr());
        libc::shm_unlink(shm_name.as_ptr());
        // close() släpper flock-låset automatiskt.
        libc::close(fd);
    }
}
