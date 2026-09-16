//! Delade definitioner för benchmark-sviten i Steg 3. Återanvänder samma
//! IPC-tekniker som Steg 1 (POSIX-delat minne) och Steg 2 (TCP), utökade
//! med en ping/pong-kvittens ("ack") så att hela tur-och-returtiden kan
//! mätas med en enda `std::time::Instant` i Producer-processen (Instant
//! är inte portabelt mellan två olika OS-processer).
//!
//! Array-längd och antal iterationer är körtidsparametrar (inte
//! kompileringskonstanter) så att samma fyra binärer kan återanvändas för
//! alla payload-storlekar i benchmark-sviten.

use std::time::Duration;

pub const SHM_NAME: &str = "/aegis_bench_shm";
pub const SEM_READY_NAME: &str = "/aegis_bench_sem_ready";
pub const SEM_ACK_NAME: &str = "/aegis_bench_sem_ack";
pub const TCP_ADDR: &str = "127.0.0.1:9002";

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
    unsafe {
        std::slice::from_raw_parts(
            values.as_ptr() as *const u8,
            values.len() * std::mem::size_of::<f64>(),
        )
    }
}

pub fn as_bytes_mut(values: &mut [f64]) -> &mut [u8] {
    unsafe {
        std::slice::from_raw_parts_mut(
            values.as_mut_ptr() as *mut u8,
            values.len() * std::mem::size_of::<f64>(),
        )
    }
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
