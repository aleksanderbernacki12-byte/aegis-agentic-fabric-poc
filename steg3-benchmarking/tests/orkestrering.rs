//! Tester for orkestratorns run_method. Fall som de riktiga binarerna
//! aldrig producerar av sig sjalva (en Consumer som faller efter sista
//! varvet, en Producer som dor eller aldrig blir redo) spelas upp med sma
//! skalskript i stallet.

use aegis_benchmarking::run_method;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

struct Skript {
    consumer_faller_efter_sista_varvet: PathBuf,
    consumer_gor_ingenting: PathBuf,
    producer_dor_efter_ready: PathBuf,
    producer_utan_ready: PathBuf,
    producer_utan_ready_pid: PathBuf,
}

/// Skriver alla skript EN gang, innan nagot test hunnit starta en process.
/// Skrivs ett skript medan ett parallellt test forkar, kan barnet arva
/// skrivdeskriptorn och exec av skriptet fallera med ETXTBSY. Darfor
/// anropar varje test den har forst, aven de som inte anvander skripten.
fn skript() -> &'static Skript {
    static SKRIPT: OnceLock<Skript> = OnceLock::new();
    SKRIPT.get_or_init(|| {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("orkestrering");
        std::fs::create_dir_all(&dir).unwrap();
        let skriv = |namn: &str, innehall: String| {
            let path = dir.join(namn);
            std::fs::write(&path, innehall).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let producer_utan_ready_pid = dir.join("producer_utan_ready.pid");
        Skript {
            // Kor den riktiga Consumern (som kvitterar alla varv korrekt)
            // och faller forst darefter - samma utfall som ett upptackt
            // valideringsfel ger.
            consumer_faller_efter_sista_varvet: skriv(
                "consumer_faller_efter_sista_varvet.sh",
                format!(
                    "#!/bin/sh\n\"{}\" \"$@\" || exit $?\nexit 3\n",
                    env!("CARGO_BIN_EXE_shm_consumer")
                ),
            ),
            consumer_gor_ingenting: skriv("consumer_gor_ingenting.sh", "#!/bin/sh\nexit 0\n".into()),
            producer_dor_efter_ready: skriv(
                "producer_dor_efter_ready.sh",
                "#!/bin/sh\necho READY\nexit 1\n".into(),
            ),
            // exec behaller PID:t, sa filen pekar pa den process som
            // run_method ansvarar for att doda.
            producer_utan_ready: skriv(
                "producer_utan_ready.sh",
                format!(
                    "#!/bin/sh\necho $$ > \"{}\"\necho HELLO\nexec sleep 30\n",
                    producer_utan_ready_pid.display()
                ),
            ),
            producer_utan_ready_pid,
        }
    })
}

/// shm_producer anvander ett fast namn och vagrar starta medan en annan
/// instans haller det (flock), sa testerna som kor den far inte overlappa.
fn shm_las() -> MutexGuard<'static, ()> {
    static LAS: Mutex<()> = Mutex::new(());
    LAS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[test]
fn lyckad_korning_ger_en_latens_per_varv() {
    skript();
    let latencies = run_method(
        Path::new(env!("CARGO_BIN_EXE_tcp_producer")),
        Path::new(env!("CARGO_BIN_EXE_tcp_consumer")),
        1000,
        3,
        &[],
    )
    .expect("en korrekt korning ska lyckas");
    assert_eq!(latencies.len(), 3);
    assert!(latencies.iter().all(|s| s.total > Duration::ZERO));
    assert!(
        latencies.iter().all(|s| s.write.is_none()),
        "TCP-vagen har ingen separat skrivloop att rapportera"
    );
}

#[test]
fn zero_copy_rapporterar_skrivtid_inom_varje_varv() {
    skript();
    let _las = shm_las();
    let samples = run_method(
        Path::new(env!("CARGO_BIN_EXE_shm_producer")),
        Path::new(env!("CARGO_BIN_EXE_shm_consumer")),
        1000,
        3,
        &[],
    )
    .expect("en korrekt korning ska lyckas");
    assert_eq!(samples.len(), 3);
    for s in &samples {
        let write = s.write.expect("Zero-Copy ska rapportera skrivtid");
        assert!(write > Duration::ZERO);
        assert!(write <= s.total, "skrivtiden {:?} > varvet {:?}", write, s.total);
    }
}

/// Regressionsskydd for fynd 10: tabellen skrevs tidigare ut med exit 0
/// trots att Consumer larmat.
#[test]
fn zero_copy_med_spinlage_rapporterar_skrivtid_inom_varje_varv() {
    skript();
    let _las = shm_las();
    let samples = run_method(
        Path::new(env!("CARGO_BIN_EXE_shm_producer")),
        Path::new(env!("CARGO_BIN_EXE_shm_consumer")),
        1000,
        3,
        &["spin"],
    )
    .expect("en korrekt korning i spinlage ska lyckas");
    assert_eq!(samples.len(), 3);
    for s in &samples {
        let write = s.write.expect("spinlaget ska ocksa rapportera skrivtid");
        assert!(write <= s.total, "skrivtiden {:?} > varvet {:?}", write, s.total);
    }
}

#[test]
fn consumer_som_faller_efter_sista_varvet_kasserar_matningen() {
    let skript = skript();
    let _las = shm_las();
    let err = run_method(
        Path::new(env!("CARGO_BIN_EXE_shm_producer")),
        &skript.consumer_faller_efter_sista_varvet,
        1000,
        3,
        &[],
    )
    .expect_err("en Consumer med felkod ska falla hela korningen, inte ge matvarden");

    let meddelande = err.to_string();
    assert!(meddelande.contains("kasseras"), "ovantat fel: {}", meddelande);
    assert!(
        meddelande.contains("consumer_faller_efter_sista_varvet.sh"),
        "felet ska namnge binaren som foll: {}",
        meddelande
    );
}

#[test]
fn producer_som_dor_mitt_i_matningen_ger_fel() {
    let skript = skript();
    let err = run_method(&skript.producer_dor_efter_ready, &skript.consumer_gor_ingenting, 1000, 3, &[])
        .expect_err("en Producer som dor ska ge fel");
    assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof, "ovantat fel: {}", err);
}

#[test]
fn producer_utan_ready_ger_fel_och_lamnas_inte_kvar() {
    let skript = skript();
    let start = Instant::now();
    let err = run_method(&skript.producer_utan_ready, &skript.consumer_gor_ingenting, 1000, 3, &[])
        .expect_err("en Producer utan READY ska ge fel, inte panik");

    assert_eq!(err.kind(), io::ErrorKind::InvalidData, "ovantat fel: {}", err);
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "run_method vantade in Producern i stallet for att doda den: {:?}",
        start.elapsed()
    );

    // Borta ur /proc betyder bade dodad OCH reap:ad. En process som bara
    // lamnats kvar lever vidare; en som dodats men inte vantats in blir
    // en zombie - bada syns har.
    let pid = std::fs::read_to_string(&skript.producer_utan_ready_pid).unwrap();
    let proc_path = format!("/proc/{}", pid.trim());
    assert!(
        !Path::new(&proc_path).exists(),
        "Producer (pid {}) finns kvar efter att run_method returnerat",
        pid.trim()
    );
}
