//! Testet spelar Producer sjalvt: skapar det delade minnet, fyller det och
//! postar semaforen. Den riktiga Producern skriver per definition korrekt
//! data, sa det ar enda vagen att na Consumers felvag.

use aegis_shm_poc::{ARRAY_LEN, SEM_NAME, SHM_NAME, SHM_SIZE};
use std::ffi::CString;
use std::process::Command;

/// Satter upp shm + semafor och skriver `varden` dit. Returnerar
/// semaforen sa att anroparen kan signalera nar datan ar pa plats.
fn forbered_delat_minne(varden: &[f64]) -> *mut libc::sem_t {
    let shm_name = CString::new(SHM_NAME).unwrap();
    let sem_name = CString::new(SEM_NAME).unwrap();

    unsafe {
        let fd = libc::shm_open(shm_name.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o600);
        assert!(fd >= 0, "shm_open misslyckades");
        assert_eq!(libc::ftruncate(fd, SHM_SIZE as libc::off_t), 0);

        let addr = libc::mmap(
            std::ptr::null_mut(),
            SHM_SIZE,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        );
        libc::close(fd);
        assert_ne!(addr, libc::MAP_FAILED, "mmap misslyckades");

        let slice = std::slice::from_raw_parts_mut(addr as *mut f64, ARRAY_LEN);
        slice.copy_from_slice(varden);
        libc::munmap(addr, SHM_SIZE);

        let sem = libc::sem_open(sem_name.as_ptr(), libc::O_CREAT, 0o600 as libc::mode_t, 0);
        assert!(!sem.is_null(), "sem_open misslyckades");
        sem
    }
}

fn stada(sem: *mut libc::sem_t) {
    let shm_name = CString::new(SHM_NAME).unwrap();
    let sem_name = CString::new(SEM_NAME).unwrap();
    unsafe {
        libc::sem_close(sem);
        libc::sem_unlink(sem_name.as_ptr());
        libc::shm_unlink(shm_name.as_ptr());
    }
}

/// Bada faserna delar shm-namn och semafor, sa de maste kora efter varandra.
#[test]
fn consumer_skiljer_korrekt_data_fran_trasig() {
    // Fas 1: samma monster som Producer skriver -> exit 0.
    let korrekt: Vec<f64> = (0..ARRAY_LEN).map(|i| i as f64 * 1.5).collect();
    let sem = forbered_delat_minne(&korrekt);
    unsafe { assert_eq!(libc::sem_post(sem), 0) };

    let output = Command::new(env!("CARGO_BIN_EXE_consumer"))
        .output()
        .expect("kunde inte starta consumer");
    assert!(
        output.status.success(),
        "korrekt data ska ge exit 0, fick {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    stada(sem);

    // Fas 2: ratt storlek, fel innehall. Consumer laser utan fel - det enda
    // som skiljer ar valideringen, som maste slaa igenom som exit-kod.
    let trasig = vec![0.0f64; ARRAY_LEN];
    let sem = forbered_delat_minne(&trasig);
    unsafe { assert_eq!(libc::sem_post(sem), 0) };

    let output = Command::new(env!("CARGO_BIN_EXE_consumer"))
        .output()
        .expect("kunde inte starta consumer");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "trasig data ska ge felkod, fick {}",
        output.status
    );
    assert!(
        stderr.contains("MISSLYCKADES"),
        "forvantade valideringsfel pa stderr, fick: {}",
        stderr
    );
    stada(sem);
}
