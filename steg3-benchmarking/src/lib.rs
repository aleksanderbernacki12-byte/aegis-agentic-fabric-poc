//! Delade definitioner för benchmark-sviten i Steg 3. Återanvänder samma
//! IPC-tekniker som Steg 1 (POSIX-delat minne) och Steg 2 (TCP), utökade
//! med en ping/pong-kvittens ("ack") så att hela tur-och-returtiden kan
//! mätas med en enda `std::time::Instant` i Producer-processen (Instant
//! är inte portabelt mellan två olika OS-processer).
//!
//! Array-längd och antal iterationer är körtidsparametrar (inte
//! kompileringskonstanter) så att samma fyra binärer kan återanvändas för
//! alla payload-storlekar i benchmark-sviten.

use std::io::{self, BufRead, BufReader};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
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

/// Hur Producer och Consumer turas om. `Semaphore` är den ursprungliga
/// vägen (två namngivna POSIX-semaforer, en syscall per signal). `Spin`
/// låter båda sidor snurra på räknare i det delade minnet i stället, så
/// handslaget slipper kärnan helt - på bekostnad av en kärna per väntande
/// sida medan den väntar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMode {
    Semaphore,
    Spin,
}

impl SyncMode {
    pub fn from_arg(arg: &str) -> Option<SyncMode> {
        match arg {
            "sem" => Some(SyncMode::Semaphore),
            "spin" => Some(SyncMode::Spin),
            _ => None,
        }
    }
}

/// I spinläget ligger två räknare först i det delade minnet, var och en på
/// en egen 128-byteslinje (cache-radens storlek på Apple Silicon; dubbelt
/// så stor som på x86), så att Producerns och Consumerns skrivningar inte
/// studsar samma rad mellan kärnorna. Datan börjar efter dem.
pub const SPIN_READY_OFFSET: usize = 0;
pub const SPIN_ACK_OFFSET: usize = 128;
pub const SPIN_DATA_OFFSET: usize = 256;
pub const SPIN_HEADER_BYTES: usize = SPIN_DATA_OFFSET;
const _: () = assert!(SPIN_ACK_OFFSET + 8 <= SPIN_DATA_OFFSET);
const _: () = assert!(SPIN_DATA_OFFSET.is_multiple_of(std::mem::align_of::<f64>()));

/// Storleken på det delade minnet, eller `None` om den spiller över usize.
pub fn shm_size(array_len: usize, mode: SyncMode) -> Option<usize> {
    let data = array_len.checked_mul(std::mem::size_of::<f64>())?;
    match mode {
        SyncMode::Semaphore => Some(data),
        SyncMode::Spin => data.checked_add(SPIN_HEADER_BYTES),
    }
}

/// Snurrar tills `counter` når `target`, med samma slags tidsgräns som
/// semaforvägen: en motpart som dött eller frusit ska ge ett fel, inte en
/// process som snurrar för evigt. Klockan läses bara var 1024:e varv,
/// eftersom själva läsningen annars blir en betydande del av väntan.
pub fn spin_wait(counter: &AtomicU64, target: u64, timeout: Duration, peer: &str) -> io::Result<()> {
    let deadline = Instant::now() + timeout;
    let mut spins: u32 = 0;
    while counter.load(Ordering::Acquire) != target {
        std::hint::spin_loop();
        spins = spins.wrapping_add(1);
        if spins.is_multiple_of(1024) && Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "Timeout efter {:?}: {} svarade inte - kraschad eller för långsam?",
                    timeout, peer
                ),
            ));
        }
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
    parse_sizes(&args)
}

/// Som `parse_args`, plus ett valfritt synkläge (`sem` eller `spin`,
/// standard `sem`) för shm-binärerna.
pub fn parse_shm_args() -> (usize, usize, SyncMode) {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 && args.len() != 4 {
        eprintln!("Användning: {} <array_len> <iterations> [sem|spin]", args[0]);
        std::process::exit(1);
    }
    let (array_len, iterations) = parse_sizes(&args);
    let mode = match args.get(3) {
        None => SyncMode::Semaphore,
        Some(raw) => SyncMode::from_arg(raw).unwrap_or_else(|| {
            eprintln!("[fel] synkläget måste vara sem eller spin (fick {:?}).", raw);
            std::process::exit(1);
        }),
    };
    if shm_size(array_len, mode).is_none() {
        eprintln!("[fel] array_len {} ger ett delat minne som spiller över usize.", array_len);
        std::process::exit(1);
    }
    (array_len, iterations, mode)
}

fn parse_sizes(args: &[String]) -> (usize, usize) {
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

/// Ett mätt varv. `write` är skrivloopens tid inom samma varv och
/// rapporteras bara av Zero-Copy-vägen. Taket och varvet mäts då i samma
/// ögonblick, så kvoten påverkas inte av att maskinens tillstånd ändras
/// mellan två separata mätningar (fynd 18).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub total: Duration,
    pub write: Option<Duration>,
}

/// Tolkar en rad från en Producer: `<total_ns>` eller `<total_ns> <skriv_ns>`.
pub fn parse_sample(line: &str) -> Option<Sample> {
    let mut fields = line.split_whitespace();
    let total = Duration::from_nanos(fields.next()?.parse().ok()?);
    let write = match fields.next() {
        Some(field) => Some(Duration::from_nanos(field.parse().ok()?)),
        None => None,
    };
    if fields.next().is_some() {
        return None;
    }
    Some(Sample { total, write })
}

fn median(values: &mut [Duration]) -> Duration {
    values.sort_unstable();
    let middle = values.len() / 2;
    if values.len().is_multiple_of(2) {
        (values[middle - 1] + values[middle]) / 2
    } else {
        values[middle]
    }
}

/// Skrivloopens andel av ett helt varv: median(skrivtid) / median(total tid).
/// Medianer, så att enstaka störda varv inte drar kvoten. `None` om något
/// varv saknar skrivtid (TCP-vägen) eller om det inte finns några varv.
pub fn write_share(samples: &[Sample]) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut writes = samples.iter().map(|s| s.write).collect::<Option<Vec<_>>>()?;
    let mut totals: Vec<Duration> = samples.iter().map(|s| s.total).collect();
    Some(median(&mut writes).as_secs_f64() / median(&mut totals).as_secs_f64())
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

fn binary_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Kör ett Producer/Consumer-par som separata processer och returnerar
/// Producers mätta varv. Tar sökvägar i stället för binärnamn så
/// att tester kan köra den mot egna, avsiktligt felande binärer.
pub fn run_method(
    producer_path: &Path,
    consumer_path: &Path,
    array_len: usize,
    iterations: usize,
    extra_args: &[&str],
) -> io::Result<Vec<Sample>> {
    let producer_bin = binary_name(producer_path);
    let consumer_bin = binary_name(consumer_path);

    let mut producer = Command::new(producer_path)
        .arg(array_len.to_string())
        .arg(iterations.to_string())
        .args(extra_args)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut producer_stdout = BufReader::new(producer.stdout.take().expect("stdout saknas"));

    // Vänta in Producers READY-signal (den har skapat shm/bundit TCP-porten)
    // innan Consumer startas - annars kan Consumer ansluta för tidigt.
    let mut line = String::new();
    producer_stdout.read_line(&mut line)?;
    if line.trim() != "READY" {
        // Producer kan fortfarande leva (t.ex. en som skrev något annat),
        // och ska inte lämnas kvar som föräldralös process.
        let _ = producer.kill();
        let _ = producer.wait();
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("förväntade READY från {}, fick: {:?}", producer_bin, line),
        ));
    }

    let mut consumer = Command::new(consumer_path)
        .arg(array_len.to_string())
        .arg(iterations.to_string())
        .args(extra_args)
        .stdout(Stdio::null())
        .spawn()?;

    let mut latencies = Vec::with_capacity(iterations);
    for i in 0..iterations {
        line.clear();
        let bytes_read = producer_stdout.read_line(&mut line)?;
        if bytes_read == 0 {
            // Producer avslutade tidigt (kraschade, eller fick timeout när
            // Consumer inte svarade) - stdout tog slut innan alla varv
            // rapporterats. Reap:a Consumer (den kan sitta i sin egen
            // timeout) innan vi ger upp, så vi inte lämnar en zombie kvar.
            let status = producer.wait()?;
            let _ = consumer.wait();
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!(
                    "{} avslutade oväntat efter {} av {} varv (status: {}). Se felmeddelandet ovan.",
                    producer_bin, i, iterations, status
                ),
            ));
        }
        let sample = parse_sample(&line).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("kunde inte tolka latensrad från {}: {:?}", producer_bin, line),
            )
        })?;
        latencies.push(sample);
    }

    // wait() ger Ok(status) även när barnet dog med felkod - statusen måste
    // inspekteras explicit. Utan detta avslutar en Consumer som upptäckt
    // valideringsfel med kod 1 utan att någon lyssnar, och tabellen skrivs
    // ut som om mätningen vore giltig.
    let producer_status = producer.wait()?;
    let consumer_status = consumer.wait()?;
    for (bin_name, status) in [
        (&producer_bin, producer_status),
        (&consumer_bin, consumer_status),
    ] {
        if !status.success() {
            return Err(io::Error::other(format!(
                "{} avslutade med {} - mätvärdena kasseras. Se felmeddelandet ovan.",
                bin_name, status
            )));
        }
    }

    Ok(latencies)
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

    fn sample(total: u64, write: Option<u64>) -> Sample {
        Sample {
            total: Duration::from_nanos(total),
            write: write.map(Duration::from_nanos),
        }
    }

    #[test]
    fn rad_med_bara_total_tid_tolkas_utan_skrivtid() {
        assert_eq!(parse_sample("1500\n"), Some(sample(1500, None)));
    }

    #[test]
    fn rad_med_total_och_skrivtid_tolkas() {
        assert_eq!(parse_sample("1500 1200\n"), Some(sample(1500, Some(1200))));
    }

    #[test]
    fn felaktiga_rader_avvisas() {
        for rad in ["", "abc", "1500 x", "1500 1200 900", "-1"] {
            assert_eq!(parse_sample(rad), None, "{:?} skulle avvisas", rad);
        }
    }

    #[test]
    fn skrivandelen_ar_kvoten_mellan_medianerna() {
        // Medianer 50 och 100: ett stort utstickande varv ska inte dra kvoten.
        let samples = [
            sample(100, Some(50)),
            sample(90, Some(40)),
            sample(10_000, Some(60)),
        ];
        assert_eq!(write_share(&samples), Some(0.5));
    }

    #[test]
    fn skrivandelens_median_vid_jamnt_antal_ar_snittet_av_mittvardena() {
        let samples = [
            sample(100, Some(40)),
            sample(300, Some(60)),
            sample(200, Some(50)),
            sample(400, Some(70)),
        ];
        // Medianer: total (200+300)/2 = 250, skriv (50+60)/2 = 55.
        let share = write_share(&samples).unwrap();
        assert!((share - 55.0 / 250.0).abs() < 1e-12, "fick {}", share);
    }

    #[test]
    fn skrivandel_saknas_utan_skrivtider() {
        assert_eq!(write_share(&[sample(100, None)]), None);
        assert_eq!(write_share(&[]), None);
    }

    #[test]
    fn synklaget_tolkas_fran_argument() {
        assert_eq!(SyncMode::from_arg("sem"), Some(SyncMode::Semaphore));
        assert_eq!(SyncMode::from_arg("spin"), Some(SyncMode::Spin));
        assert_eq!(SyncMode::from_arg("futex"), None);
    }

    #[test]
    fn spinlaget_lagger_raknarna_fore_datan() {
        assert_eq!(shm_size(10, SyncMode::Semaphore), Some(80));
        assert_eq!(shm_size(10, SyncMode::Spin), Some(80 + SPIN_HEADER_BYTES));
        // Spinlagets extra bytes far inte heller spilla over usize.
        assert_eq!(shm_size(usize::MAX / 8, SyncMode::Spin), None);
    }

    #[test]
    fn spinvantan_slapps_nar_motparten_raknar_upp() {
        let counter = std::sync::Arc::new(AtomicU64::new(0));
        let writer = std::sync::Arc::clone(&counter);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            writer.store(1, Ordering::Release);
        });
        spin_wait(&counter, 1, Duration::from_secs(5), "Producer")
            .expect("vantan ska slappas nar raknaren nar malet");
    }

    #[test]
    fn spinvantan_ger_upp_efter_tidsgransen() {
        let counter = AtomicU64::new(0);
        let start = Instant::now();
        let err = spin_wait(&counter, 1, Duration::from_millis(200), "Producer")
            .expect_err("en motpart som aldrig svarar ska ge timeout");
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= Duration::from_millis(200));
        assert!(err.to_string().contains("Producer"), "felet ska namnge motparten: {}", err);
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
