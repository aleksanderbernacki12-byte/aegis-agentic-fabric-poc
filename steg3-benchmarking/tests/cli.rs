//! Integrationstester som kor de riktiga binarerna som separata processer.
//! Poangen ar att fanga precis de fel som tva stresstestrundor hittade for
//! hand: ogiltig indata som slinker igenom, och en trasig overforing som
//! anda rapporteras som lyckad.

use aegis_benchmarking::{parse_sample, SEM_ACK_NAME, SEM_READY_NAME, SHM_NAME};
use std::ffi::CString;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// Rensar bort shm-objekt och semaforer som en dodad Producer lamnat kvar.
/// En kvarliggande semafor med raknare > 0 skulle annars fa nasta korning
/// att se "data redo" innan datan faktiskt skrivits.
fn rensa_ipc_resurser() {
    let shm = CString::new(SHM_NAME).unwrap();
    let ready = CString::new(SEM_READY_NAME).unwrap();
    let ack = CString::new(SEM_ACK_NAME).unwrap();
    unsafe {
        libc::shm_unlink(shm.as_ptr());
        libc::sem_unlink(ready.as_ptr());
        libc::sem_unlink(ack.as_ptr());
    }
}

#[test]
fn ogiltiga_argument_avvisas_utan_panik() {
    // 2^61 element * 8 bytes = exakt 2^64, dvs spiller over usize och gav
    // tidigare en tyst wrappad allokering med fabricerade matresultat.
    let fall: [(&str, &str, &str); 4] = [
        ("0", "10", "noll element"),
        ("2305843009213693952", "10", "bytestorlek spiller over usize"),
        ("abc", "10", "icke-numeriskt array_len"),
        ("1000", "0", "noll varv"),
    ];

    for (array_len, iterations, beskrivning) in fall {
        let output = Command::new(env!("CARGO_BIN_EXE_shm_producer"))
            .args([array_len, iterations])
            .output()
            .expect("kunde inte starta shm_producer");
        let stderr = String::from_utf8_lossy(&output.stderr);

        assert!(
            !output.status.success(),
            "{}: forvantade felkod, fick {}",
            beskrivning,
            output.status
        );
        assert!(
            stderr.contains("[fel]"),
            "{}: forvantade ett [fel]-meddelande, fick: {}",
            beskrivning,
            stderr
        );
        assert!(
            !stderr.contains("panicked"),
            "{}: ogiltig indata ska avvisas, inte panika: {}",
            beskrivning,
            stderr
        );
    }
}

/// Bada faserna delar samma shm-namn och semaforer, sa de maste kora efter
/// varandra - darfor ett enda test istallet for tva parallella.
#[test]
fn shm_vagen_lyckas_med_matchande_argument_och_faller_med_felmatchade() {
    rensa_ipc_resurser();

    // Fas 1: matchande argument -> exit 0 och exakt en latensrad per varv.
    let mut producer = Command::new(env!("CARGO_BIN_EXE_shm_producer"))
        .args(["1000", "3"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("kunde inte starta shm_producer");
    let mut producer_stdout = BufReader::new(producer.stdout.take().unwrap());

    let mut line = String::new();
    producer_stdout.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "READY", "Producer signalerade inte READY");

    let consumer = Command::new(env!("CARGO_BIN_EXE_shm_consumer"))
        .args(["1000", "3"])
        .stdout(Stdio::null())
        .status()
        .expect("kunde inte starta shm_consumer");
    assert!(consumer.success(), "Consumer misslyckades: {}", consumer);

    let mut latensrader = 0;
    loop {
        line.clear();
        if producer_stdout.read_line(&mut line).unwrap() == 0 {
            break;
        }
        if !line.trim().is_empty() {
            let sample = parse_sample(&line)
                .unwrap_or_else(|| panic!("ovantad rad fran Producer: {:?}", line));
            assert!(sample.write.is_some(), "skrivtid saknas: {:?}", line);
            latensrader += 1;
        }
    }
    assert_eq!(latensrader, 3, "forvantade en latensrad per varv");
    assert!(producer.wait().unwrap().success());

    // Fas 2: Consumer forvantar sig en annan storlek an den Producer
    // allokerat. Utan fstat-kontrollen blev detta ett Bus error.
    let mut producer = Command::new(env!("CARGO_BIN_EXE_shm_producer"))
        .args(["1000", "3"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("kunde inte starta shm_producer");
    let mut producer_stdout = BufReader::new(producer.stdout.take().unwrap());
    line.clear();
    producer_stdout.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "READY");

    let felmatchad = Command::new(env!("CARGO_BIN_EXE_shm_consumer"))
        .args(["2000", "3"])
        .output()
        .expect("kunde inte starta shm_consumer");
    assert!(
        !felmatchad.status.success(),
        "felmatchad array_len ska ge felkod, fick {}",
        felmatchad.status
    );
    assert!(
        String::from_utf8_lossy(&felmatchad.stderr).contains("Storleksmissmatch"),
        "forvantade ett storleksfel, fick: {}",
        String::from_utf8_lossy(&felmatchad.stderr)
    );

    // Producer star kvar och vantar pa en kvittens som aldrig kommer.
    let _ = producer.kill();
    let _ = producer.wait();
    rensa_ipc_resurser();
}

#[test]
fn tcp_vagen_lyckas_med_matchande_argument() {
    let mut producer = Command::new(env!("CARGO_BIN_EXE_tcp_producer"))
        .args(["1000", "3"])
        .stdout(Stdio::piped())
        .spawn()
        .expect("kunde inte starta tcp_producer");
    let mut producer_stdout = BufReader::new(producer.stdout.take().unwrap());

    let mut line = String::new();
    producer_stdout.read_line(&mut line).unwrap();
    assert_eq!(line.trim(), "READY", "Producer signalerade inte READY");

    let consumer = Command::new(env!("CARGO_BIN_EXE_tcp_consumer"))
        .args(["1000", "3"])
        .stdout(Stdio::null())
        .status()
        .expect("kunde inte starta tcp_consumer");
    assert!(consumer.success(), "Consumer misslyckades: {}", consumer);

    let mut latensrader = 0;
    loop {
        line.clear();
        if producer_stdout.read_line(&mut line).unwrap() == 0 {
            break;
        }
        if !line.trim().is_empty() {
            latensrader += 1;
        }
    }
    assert_eq!(latensrader, 3, "forvantade en latensrad per varv");
    assert!(producer.wait().unwrap().success());
}
