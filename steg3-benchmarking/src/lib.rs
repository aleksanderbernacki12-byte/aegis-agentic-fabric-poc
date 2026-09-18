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
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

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
    // Rå panic här skulle ställa sig underligt bredvid de tydliga
    // felmeddelandena strax nedan - all ogiltig indata rapporteras likadant.
    let parse = |raw: &str, name: &str| -> usize {
        match raw.parse() {
            Ok(value) => value,
            Err(_) => {
                eprintln!("[fel] {} måste vara ett positivt heltal (fick {:?}).", name, raw);
                std::process::exit(1);
            }
        }
    };
    let array_len = parse(&args[1], "array_len");
    let iterations = parse(&args[2], "iterations");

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

/// `accept()` med tidsgräns. `TcpListener` i std saknar en sådan, och utan
/// den väntar Producer för evigt om Consumer aldrig startar. Lämnar
/// `listener` i icke-blockerande läge. Körs en gång före mätloopen, så
/// pollningsintervallet påverkar inga mätvärden.
pub fn accept_with_timeout(
    listener: &TcpListener,
    timeout: Duration,
) -> io::Result<(TcpStream, SocketAddr)> {
    listener.set_nonblocking(true)?;
    let deadline = Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, peer)) => {
                // På BSD/macOS ärver den accepterade socketen lyssnarens
                // O_NONBLOCK, och write_all/read_exact skulle då ge
                // WouldBlock mitt i överföringen i stället för att vänta.
                stream.set_nonblocking(false)?;
                return Ok((stream, peer));
            }
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if Instant::now() >= deadline {
                    return Err(io::Error::new(
                        io::ErrorKind::TimedOut,
                        format!("Timeout efter {:?}: ingen Consumer anslöt", timeout),
                    ));
                }
                thread::sleep(Duration::from_millis(5));
            }
            Err(err) => return Err(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn nanos(values: &[u64]) -> Vec<Duration> {
        values.iter().map(|n| Duration::from_nanos(*n)).collect()
    }

    #[test]
    fn snittet_beraknas_over_alla_varv() {
        let mut latencies = nanos(&[10, 20, 30, 40]);
        let stats = compute_stats(&mut latencies, 1);
        assert_eq!(stats.average, Duration::from_nanos(25));
    }

    #[test]
    fn stats_ar_oberoende_av_inmatningsordning() {
        let mut stigande = nanos(&[1, 2, 3, 4, 5]);
        let mut blandad = nanos(&[4, 1, 5, 3, 2]);
        let a = compute_stats(&mut stigande, 1_000);
        let b = compute_stats(&mut blandad, 1_000);
        assert_eq!(a.average, b.average);
        assert_eq!(a.p99, b.p99);
    }

    #[test]
    fn p99_anvander_nearest_rank() {
        // 100 varv, 1..=100 ns: nearest-rank ger index 99, alltsa det
        // hogsta vardet. Testet last fast beteendet sa att en andring av
        // percentilformeln inte kan ske obemarkt.
        let mut latencies: Vec<Duration> = (1..=100).map(Duration::from_nanos).collect();
        let stats = compute_stats(&mut latencies, 1);
        assert_eq!(stats.p99, Duration::from_nanos(100));
    }

    #[test]
    fn p99_klarar_farre_varv_an_hundra() {
        let mut latencies = nanos(&[7]);
        let stats = compute_stats(&mut latencies, 1);
        assert_eq!(stats.p99, Duration::from_nanos(7));
    }

    #[test]
    fn genomstromning_raknas_i_decimal_mb() {
        // 1 MB per varv pa exakt 1 s = 1,0 MB/s.
        let mut latencies = vec![Duration::from_secs(1)];
        let stats = compute_stats(&mut latencies, 1_000_000);
        assert!((stats.throughput_mb_s - 1.0).abs() < f64::EPSILON);
    }

    #[test]
    fn producer_och_consumer_delar_samma_forvantade_monster() {
        assert_eq!(expected_value(0), 0.0);
        assert_eq!(expected_value(2), 3.0);
    }

    #[test]
    fn bytevyn_tacker_hela_arrayen_och_delar_minne_med_den() {
        let mut values = vec![0.0f64; 4];
        assert_eq!(as_bytes(&values).len(), 4 * std::mem::size_of::<f64>());

        // Skrivning via bytevyn maste synas som flyttal i samma buffert -
        // det ar hela forutsattningen for zero-copy-vagen.
        let pattern = 1.5f64.to_ne_bytes();
        as_bytes_mut(&mut values)[..8].copy_from_slice(&pattern);
        assert_eq!(values[0], 1.5);
    }

    #[test]
    fn varje_payload_storlek_har_arbete_att_utfora() {
        for size in payload_sizes() {
            assert!(size.array_len > 0, "{} saknar element", size.label);
            assert!(size.iterations > 0, "{} saknar varv", size.label);
        }
    }

    #[test]
    fn accept_ger_upp_efter_tidsgransen() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let start = Instant::now();
            let result = accept_with_timeout(&listener, Duration::from_millis(200));
            let _ = tx.send((result.map(|_| ()), start.elapsed()));
        });

        // Vaktar mot regressionen själv: en accept utan tidsgräns ska få
        // testet att FALLA här, inte att hänga för evigt.
        let (result, elapsed) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("accept_with_timeout hängde - tidsgränsen gäller inte");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(elapsed >= Duration::from_millis(200), "gav upp för tidigt: {:?}", elapsed);
    }

    #[test]
    fn accept_tar_emot_en_sen_men_giltig_anslutning() {
        // En naiv icke-blockerande accept ger WouldBlock direkt; väntan
        // måste fortsätta tills Consumer faktiskt dyker upp.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            TcpStream::connect(addr).unwrap()
        });

        accept_with_timeout(&listener, Duration::from_secs(5))
            .expect("en anslutning inom tidsgränsen ska accepteras");
        client.join().unwrap();
    }
}
