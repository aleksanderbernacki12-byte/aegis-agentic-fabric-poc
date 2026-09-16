//! Consumer för zero-copy-mätningen. Ansluter till det redan skapade
//! delade minnet och kör `iterations + 1` varv (varv 0 är Producers
//! ouppvärmda warm-up - Consumer deltar i samma antal handslag men bryr
//! sig inte om vilket varv det är): vänta på data (sem_wait, med
//! timeout), validera första/sista värdet, skicka kvittens (sem_post).

use aegis_benchmarking::{
    expected_value, parse_args, sem_wait_with_timeout, SEM_ACK_NAME, SEM_READY_NAME, SHM_NAME,
};
use std::ffi::CString;
use std::io;
use std::ptr;

fn main() -> io::Result<()> {
    let (array_len, iterations) = parse_args();
    let shm_size = array_len * std::mem::size_of::<f64>();

    let shm_name = CString::new(SHM_NAME).unwrap();
    let sem_ready_name = CString::new(SEM_READY_NAME).unwrap();
    let sem_ack_name = CString::new(SEM_ACK_NAME).unwrap();

    let fd = unsafe { libc::shm_open(shm_name.as_ptr(), libc::O_RDONLY, 0) };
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
            "[shm_consumer] Storleksmissmatch: Producer allokerade {} bytes, denna Consumer förväntar sig {} bytes (array_len={}). Kontrollera att Producer och Consumer startas med samma array_len.",
            actual_size, shm_size, array_len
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

    let sem_ready = unsafe { libc::sem_open(sem_ready_name.as_ptr(), 0) };
    let sem_ack = unsafe { libc::sem_open(sem_ack_name.as_ptr(), 0) };
    if sem_ready.is_null() || sem_ack.is_null() {
        let err = io::Error::last_os_error();
        unsafe { libc::munmap(addr, shm_size) };
        return Err(err);
    }

    let shared = unsafe { std::slice::from_raw_parts(addr as *const f64, array_len) };
    let mut mismatches = 0u32;

    for _ in 0..=iterations {
        if let Err(err) = unsafe { sem_wait_with_timeout(sem_ready, "Producer") } {
            eprintln!("[shm_consumer] {}", err);
            unsafe {
                libc::sem_close(sem_ready);
                libc::sem_close(sem_ack);
                libc::munmap(addr, shm_size);
            }
            return Err(err);
        }

        if shared[0] != expected_value(0) || shared[array_len - 1] != expected_value(array_len - 1)
        {
            mismatches += 1;
        }

        unsafe { libc::sem_post(sem_ack) };
    }

    unsafe {
        libc::sem_close(sem_ready);
        libc::sem_close(sem_ack);
        libc::munmap(addr, shm_size);
    }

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
