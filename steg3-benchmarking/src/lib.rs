//! Delade definitioner för benchmark-sviten i Steg 3. Återanvänder samma
//! IPC-tekniker som Steg 1 (POSIX-delat minne) och Steg 2 (TCP), utökade
//! med en ping/pong-kvittens ("ack") så att hela tur-och-returtiden kan
//! mätas med en enda `std::time::Instant` i Producer-processen (Instant
//! är inte portabelt mellan två olika OS-processer).
//!
//! Array-längd och antal iterationer är körtidsparametrar (inte
//! kompileringskonstanter) så att samma fyra binärer kan återanvändas för
//! alla payload-storlekar i benchmark-sviten.

use std::io;
use std::time::Duration;

pub const SHM_NAME: &str = "/aegis_bench_shm";
pub const SEM_READY_NAME: &str = "/aegis_bench_sem_ready";
pub const SEM_ACK_NAME: &str = "/aegis_bench_sem_ack";
pub const TCP_ADDR: &str = "127.0.0.1:9002";

/// Hur länge en sida väntar på motpartens sem_post innan den ger upp.
/// Långt över den faktiska varvtiden vid alla payload-storlekar
/// (millisekunder till tiotals millisekunder) men kort nog att inte hänga
/// operatören i onödan om motparten har kraschat.
pub const SEM_TIMEOUT_SECS: i64 = 10;

/// Timeout på TCP-läsning och -skrivning. Samma resonemang som
/// `SEM_TIMEOUT_SECS`: TCP upptäcker bara en DÖD motpart (via RST), inte
/// en som står stilla. En fryst Consumer (SIGSTOP, swap-storm,
/// schemaläggningssvält) fyller socket-buffertarna och får annars
/// `write_all` att blockera för evigt, utan felmeddelande.
pub const IO_TIMEOUT_SECS: u64 = 10;

/// `sem_wait` med en absolut deadline: om motparten (Producer/Consumer)
/// har kraschat eller blivit dödad utan att posta, väntar en vanlig
/// `sem_wait` annars för evigt utan felmeddelande. Se fyndet i README/docs
/// om varför det är farligt - TCP upptäcker en död motpart automatiskt
/// (ECONNRESET), en semafor gör det inte.
///
/// # Safety
/// `sem` måste vara en giltig, icke-null pekare till en semafor öppnad med
/// `sem_open`, som fortfarande lever (inte `sem_close`:ad) vid anropet.
pub unsafe fn sem_wait_with_timeout(sem: *mut libc::sem_t, peer: &str) -> io::Result<()> {
    let mut deadline = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut deadline) } != 0 {
        return Err(io::Error::last_os_error());
    }
    deadline.tv_sec += SEM_TIMEOUT_SECS;

    if unsafe { libc::sem_timedwait(sem, &deadline) } != 0 {
        let err = io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::ETIMEDOUT) {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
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

pub struct PayloadSize {
    pub label: &'static str,
    pub array_len: usize,
    pub iterations: usize,
}

/// Fyra payload-storlekar för att visa att zero-copy-fördelen växer med
/// datastorleken: vid små payloads dominerar kvittens-/syscall-overheaden
/// (i princip samma för båda metoderna), men vid stora payloads dominerar
/// den faktiska minneskopieringen som TCP-stacken tvingas göra och som
/// zero-copy helt undviker. Iterationsantalet skalas ner för de större
/// storlekarna så att den totala körtiden hålls rimlig.
pub fn payload_sizes() -> Vec<PayloadSize> {
    vec![
        PayloadSize {
            label: "800 KB",
            array_len: 100_000,
            iterations: 10_000,
        },
        PayloadSize {
            label: "10 MB",
            array_len: 1_250_000,
            iterations: 2_000,
        },
        PayloadSize {
            label: "100 MB",
            array_len: 12_500_000,
            iterations: 200,
        },
        PayloadSize {
            label: "500 MB",
            array_len: 62_500_000,
            iterations: 50,
        },
    ]
}

/// Tolkar en `f64`-slice som rå bytes utan att konvertera element för
/// element - se motsvarande förklaring i Steg 2.
pub fn as_bytes(values: &[f64]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(values.as_ptr() as *const u8, std::mem::size_of_val(values)) }
}

pub fn as_bytes_mut(values: &mut [f64]) -> &mut [u8] {
    let len = std::mem::size_of_val(values);
    unsafe { std::slice::from_raw_parts_mut(values.as_mut_ptr() as *mut u8, len) }
}

/// Deterministiskt testmönster, samma som i Steg 1 och 2, så Consumer kan
/// validera datan på nytt varje varv.
pub fn expected_value(i: usize) -> f64 {
    i as f64 * 1.5
}

/// Läser `array_len` och `iterations` som positionsargument. Delad av alla
/// fyra producer/consumer-binärerna för att undvika duplicerad parsing.
pub fn parse_args() -> (usize, usize) {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        eprintln!("Användning: {} <array_len> <iterations>", args[0]);
        std::process::exit(1);
    }
    let array_len: usize = args[1].parse().expect("array_len måste vara ett heltal");
    let iterations: usize = args[2].parse().expect("iterations måste vara ett heltal");

    // Ett array_len vars bytestorlek spiller över usize ger annars en tyst
    // wrappad (alldeles för liten) allokering, plus en slice vars längd
    // inte motsvarar minnet bakom den. Resultatet blir inte en krasch utan
    // något värre för ett mätverktyg: en "lyckad" körning som rapporterar
    // fabricerade siffror.
    if array_len == 0 || array_len.checked_mul(std::mem::size_of::<f64>()).is_none() {
        eprintln!(
            "[fel] array_len måste vara > 0 och array_len * {} får inte spilla över usize (fick {}).",
            std::mem::size_of::<f64>(),
            array_len
        );
        std::process::exit(1);
    }
    if iterations == 0 {
        eprintln!("[fel] iterations måste vara > 0.");
        std::process::exit(1);
    }

    (array_len, iterations)
}

pub struct Stats {
    pub average: Duration,
    pub p99: Duration,
    pub throughput_mb_s: f64,
}

/// Beräknar snitt, p99 och genomströmning ur en lista latenser. Sorterar
/// listan på plats (nearest-rank-metoden för percentiler).
pub fn compute_stats(latencies: &mut [Duration], bytes_per_iteration: usize) -> Stats {
    latencies.sort_unstable();
    let n = latencies.len();

    let sum: Duration = latencies.iter().copied().sum();
    let average = sum / n as u32;

    let p99_index = (((n as f64) * 0.99) as usize).min(n - 1);
    let p99 = latencies[p99_index];

    // Decimal MB (10^6 bytes), inte MiB - matchar konventionen i t.ex. iperf.
    let throughput_mb_s = (bytes_per_iteration as f64 / 1_000_000.0) / average.as_secs_f64();

    Stats {
        average,
        p99,
        throughput_mb_s,
    }
}
