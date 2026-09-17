//! Process B (Consumer): ansluter till ett redan existerande POSIX-delat
//! minnesblock, väntar (blockerande) på att Producer signalerar att datan
//! är redo, och läser sedan av första och sista värdet direkt ur det
//! delade minnet - utan kopiering eller deserialisering.

use aegis_shm_poc::{sem_wait_with_timeout, SharedData, ARRAY_LEN, SEM_NAME, SHM_NAME, SHM_SIZE};
use std::ffi::CString;
use std::io;
use std::ptr;

fn main() -> io::Result<()> {
    let shm_name = CString::new(SHM_NAME).expect("SHM_NAME innehåller en ogiltig nolbyte");
    let sem_name = CString::new(SEM_NAME).expect("SEM_NAME innehåller en ogiltig nolbyte");

    // Öppna det delade minnet som Producer redan har skapat. Ingen
    // O_CREAT här: Consumer ska ansluta till ett existerande block, inte
    // skapa ett eget.
    let fd = unsafe { libc::shm_open(shm_name.as_ptr(), libc::O_RDONLY, 0) };
    if fd < 0 {
        eprintln!("[Consumer] Kunde inte öppna delat minne. Har Producer startats först?");
        return Err(io::Error::last_os_error());
    }

    let addr = unsafe {
        libc::mmap(
            ptr::null_mut(),
            SHM_SIZE,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    unsafe { libc::close(fd) };
    if addr == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }

    let sem = unsafe { libc::sem_open(sem_name.as_ptr(), 0) };
    if sem.is_null() {
        let err = io::Error::last_os_error();
        unsafe { libc::munmap(addr, SHM_SIZE) };
        eprintln!("[Consumer] Kunde inte öppna semaforen. Har Producer startats först?");
        return Err(err);
    }

    println!("[Consumer] Väntar på att Producer ska bli klar (sem_wait, med timeout)...");
    if let Err(err) = unsafe { sem_wait_with_timeout(sem, "Producer") } {
        eprintln!("[Consumer] {}", err);
        unsafe {
            libc::sem_close(sem);
            libc::munmap(addr, SHM_SIZE);
        }
        return Err(err);
    }

    // sem_wait garanterar (happens-before, per POSIX) att alla skrivningar
    // Producer gjorde innan sem_post nu är synliga här. Ingen kopiering av
    // datan sker - vi läser direkt ur det inmappade minnesblocket.
    let shared = unsafe { &*(addr as *const SharedData) };
    let first = shared.values[0];
    let last = shared.values[ARRAY_LEN - 1];

    println!("[Consumer] Data mottagen direkt från delat minne (zero-copy).");
    println!("[Consumer] Första värdet: {}", first);
    println!("[Consumer] Sista värdet:  {}", last);

    let expected_first = 0.0_f64;
    let expected_last = (ARRAY_LEN - 1) as f64 * 1.5;
    let valid = first == expected_first && last == expected_last;
    if valid {
        println!("[Consumer] Validering OK - datan matchar förväntat mönster.");
    } else {
        eprintln!("[Consumer] Validering MISSLYCKADES - oväntade värden.");
    }

    unsafe {
        libc::sem_close(sem);
        libc::munmap(addr, SHM_SIZE);
    }

    // Felkod, inte bara ett meddelande på stderr: ett skript som kör
    // Consumer ska kunna skilja en lyckad överföring från en trasig.
    // Frigivningen ovan sker först, så felvägen inte läcker mappningen.
    if !valid {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "datan i delat minne matchade inte förväntat mönster",
        ));
    }

    Ok(())
}
