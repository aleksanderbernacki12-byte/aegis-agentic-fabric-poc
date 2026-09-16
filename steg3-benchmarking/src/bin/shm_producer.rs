//! Producer för zero-copy-mätningen. Skapar det delade minnet och två
//! semaforer EN gång, kör sedan `iterations + 1` varv (varv 0 är en
//! ouppvärmd warm-up som inte mäts - den värmer upp sidtabeller/fysiska
//! sidor för det färska mmap-blocket så page faults inte snedvrider de
//! riktiga mätningarna, särskilt viktigt vid stora payloads med få varv).
//! Varje mätt varv: skriv data -> sem_post (redo) -> sem_wait (ack).
//!
//! Skriver "READY" till stdout när uppsättningen är klar, och skriver
//! sedan ut alla uppmätta latenser (nanosekunder, en per rad) när loopen
//! är klar - benchmark-orkestratorn läser båda delarna.

use aegis_benchmarking::{expected_value, parse_args, SEM_ACK_NAME, SEM_READY_NAME, SHM_NAME};
use std::ffi::CString;
use std::io::{self, Write};
use std::ptr;
use std::time::Instant;

fn main() -> io::Result<()> {
    let (array_len, iterations) = parse_args();
    let shm_size = array_len * std::mem::size_of::<f64>();

    let shm_name = CString::new(SHM_NAME).unwrap();
    let sem_ready_name = CString::new(SEM_READY_NAME).unwrap();
    let sem_ack_name = CString::new(SEM_ACK_NAME).unwrap();

    // Städa bort kvarlämningar från en tidigare, avbruten körning.
    unsafe {
        libc::shm_unlink(shm_name.as_ptr());
        libc::sem_unlink(sem_ready_name.as_ptr());
        libc::sem_unlink(sem_ack_name.as_ptr());
    }

    let fd = unsafe {
        libc::shm_open(
            shm_name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL | libc::O_RDWR,
            0o600,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }

    if unsafe { libc::ftruncate(fd, shm_size as libc::off_t) } != 0 {
        let err = io::Error::last_os_error();
        unsafe {
            libc::close(fd);
            libc::shm_unlink(shm_name.as_ptr());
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
    unsafe { libc::close(fd) };
    if addr == libc::MAP_FAILED {
        let err = io::Error::last_os_error();
        unsafe { libc::shm_unlink(shm_name.as_ptr()) };
        return Err(err);
    }

    let sem_ready = unsafe {
        libc::sem_open(
            sem_ready_name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL,
            0o600u32,
            0u32,
        )
    };
    let sem_ack = unsafe {
        libc::sem_open(
            sem_ack_name.as_ptr(),
            libc::O_CREAT | libc::O_EXCL,
            0o600u32,
            0u32,
        )
    };
    if sem_ready.is_null() || sem_ack.is_null() {
        let err = io::Error::last_os_error();
        cleanup(
            addr,
            shm_size,
            sem_ready,
            sem_ack,
            &shm_name,
            &sem_ready_name,
            &sem_ack_name,
        );
        return Err(err);
    }

    let shared = unsafe { std::slice::from_raw_parts_mut(addr as *mut f64, array_len) };

    println!("READY");
    io::stdout().flush()?;

    let mut latencies = Vec::with_capacity(iterations);
    for i in 0..=iterations {
        let start = Instant::now();

        for j in 0..array_len {
            shared[j] = expected_value(j);
        }
        unsafe { libc::sem_post(sem_ready) };
        unsafe { libc::sem_wait(sem_ack) };

        if i > 0 {
            latencies.push(start.elapsed());
        }
    }

    cleanup(
        addr,
        shm_size,
        sem_ready,
        sem_ack,
        &shm_name,
        &sem_ready_name,
        &sem_ack_name,
    );

    let mut out = io::stdout().lock();
    for latency in &latencies {
        writeln!(out, "{}", latency.as_nanos())?;
    }

    Ok(())
}

fn cleanup(
    addr: *mut libc::c_void,
    shm_size: usize,
    sem_ready: *mut libc::sem_t,
    sem_ack: *mut libc::sem_t,
    shm_name: &CString,
    sem_ready_name: &CString,
    sem_ack_name: &CString,
) {
    unsafe {
        libc::munmap(addr, shm_size);
        if !sem_ready.is_null() {
            libc::sem_close(sem_ready);
        }
        if !sem_ack.is_null() {
            libc::sem_close(sem_ack);
        }
        libc::sem_unlink(sem_ready_name.as_ptr());
        libc::sem_unlink(sem_ack_name.as_ptr());
        libc::shm_unlink(shm_name.as_ptr());
    }
}
