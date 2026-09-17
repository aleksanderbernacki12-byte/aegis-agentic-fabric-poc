//! Steg 3: Benchmark-orkestrator. Spawnar Producer/Consumer-paren för
//! både Zero-Copy (delat minne) och TCP som riktiga child-processer -
//! samma minnesisolering och nätverksöverföring som i Steg 1 och 2 - för
//! varje payload-storlek i `payload_sizes()`, samlar in per-varvs-
//! latenser och skriver ut en jämförande tabell.

use aegis_benchmarking::{compute_stats, payload_sizes, Stats};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Hittar en syskon-binär i samma target-katalog som denna körbara fil,
/// t.ex. target/release/shm_producer bredvid target/release/benchmark.
fn sibling_binary(name: &str) -> PathBuf {
    let mut path = std::env::current_exe().expect("kunde inte slå upp egen körbar fil");
    path.set_file_name(name);
    path
}

fn run_method(
    producer_bin: &str,
    consumer_bin: &str,
    array_len: usize,
    iterations: usize,
) -> io::Result<Vec<Duration>> {
    let mut producer = Command::new(sibling_binary(producer_bin))
        .arg(array_len.to_string())
        .arg(iterations.to_string())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut producer_stdout = BufReader::new(producer.stdout.take().expect("stdout saknas"));

    // Vänta in Producers READY-signal (den har skapat shm/bundit TCP-porten)
    // innan Consumer startas - annars kan Consumer ansluta för tidigt.
    let mut line = String::new();
    producer_stdout.read_line(&mut line)?;
    if line.trim() != "READY" {
        panic!("förväntade READY från {}, fick: {:?}", producer_bin, line);
    }

    let mut consumer = Command::new(sibling_binary(consumer_bin))
        .arg(array_len.to_string())
        .arg(iterations.to_string())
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
        let nanos: u64 = line.trim().parse().map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("kunde inte tolka latensrad från {}: {:?}", producer_bin, line),
            )
        })?;
        latencies.push(Duration::from_nanos(nanos));
    }

    // wait() ger Ok(status) även när barnet dog med felkod - statusen måste
    // inspekteras explicit. Utan detta avslutar en Consumer som upptäckt
    // valideringsfel med kod 1 utan att någon lyssnar, och tabellen skrivs
    // ut som om mätningen vore giltig.
    let producer_status = producer.wait()?;
    let consumer_status = consumer.wait()?;
    for (bin_name, status) in [
        (producer_bin, producer_status),
        (consumer_bin, consumer_status),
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

fn print_row(size_label: &str, method: &str, stats: &Stats, speedup: Option<f64>) {
    let avg = format!("{:?}", stats.average);
    let p99 = format!("{:?}", stats.p99);
    let throughput = format!("{:.1} MB/s", stats.throughput_mb_s);
    let speedup_str = match speedup {
        Some(x) => format!("{:.1}x", x),
        None => "-".to_string(),
    };

    println!(
        "{:<8} {:<10} {:>14} {:>14} {:>16} {:>10}",
        size_label, method, avg, p99, throughput, speedup_str
    );
}

fn main() -> io::Result<()> {
    println!("=== Aegis Agentic Fabric — Benchmark: Zero-Copy vs TCP över flera payload-storlekar ===");
    println!();
    println!(
        "{:<8} {:<10} {:>14} {:>14} {:>16} {:>10}",
        "Storlek", "Metod", "Avg", "p99", "Throughput", "Snabbare"
    );
    println!("{}", "-".repeat(78));

    for size in payload_sizes() {
        let bytes_per_iteration = size.array_len * std::mem::size_of::<f64>();

        print!(
            "[{}] Kör Zero-Copy ({} mätta varv + 1 warm-up)... ",
            size.label, size.iterations
        );
        io::stdout().flush()?;
        let mut shm_latencies = run_method("shm_producer", "shm_consumer", size.array_len, size.iterations)?;
        let shm_stats = compute_stats(&mut shm_latencies, bytes_per_iteration);
        println!("klar.");

        print!(
            "[{}] Kör TCP ({} mätta varv + 1 warm-up)... ",
            size.label, size.iterations
        );
        io::stdout().flush()?;
        let mut tcp_latencies = run_method("tcp_producer", "tcp_consumer", size.array_len, size.iterations)?;
        let tcp_stats = compute_stats(&mut tcp_latencies, bytes_per_iteration);
        println!("klar.");

        let speedup = tcp_stats.average.as_secs_f64() / shm_stats.average.as_secs_f64();

        print_row(size.label, "Zero-Copy", &shm_stats, Some(speedup));
        print_row("", "TCP", &tcp_stats, None);
    }

    Ok(())
}
