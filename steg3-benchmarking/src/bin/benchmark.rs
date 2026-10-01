//! Steg 3: Benchmark-orkestrator. Spawnar Producer/Consumer-paren för
//! både Zero-Copy (delat minne) och TCP som riktiga child-processer -
//! samma minnesisolering och nätverksöverföring som i Steg 1 och 2 - för
//! varje payload-storlek i `payload_sizes()`, samlar in per-varvs-
//! latenser och skriver ut en jämförande tabell. Skrivandelen är
//! Zero-Copy-varvets skrivloop som andel av hela varvet, mätt i samma varv
//! (median mot median): hur nära taket - en ren skrivning - överföringen
//! ligger. "ZC spin" är samma zero-copy-väg med handslaget gjort via
//! räknare i det delade minnet i stället för semaforer; båda jämförs mot
//! samma TCP-körning.

use aegis_benchmarking::{compute_stats, payload_sizes, run_method, write_share, Sample, Stats};
use std::io::{self, Write};
use std::path::PathBuf;
use std::time::Duration;

/// Hittar en syskon-binär i samma target-katalog som denna körbara fil,
/// t.ex. target/release/shm_producer bredvid target/release/benchmark.
fn sibling_binary(name: &str) -> PathBuf {
    let mut path = std::env::current_exe().expect("kunde inte slå upp egen körbar fil");
    path.set_file_name(name);
    path
}

fn totals(samples: &[Sample]) -> Vec<Duration> {
    samples.iter().map(|s| s.total).collect()
}

fn print_row(
    size_label: &str,
    method: &str,
    stats: &Stats,
    speedup: Option<f64>,
    share: Option<f64>,
) {
    let avg = format!("{:?}", stats.average);
    let p99 = format!("{:?}", stats.p99);
    let throughput = format!("{:.1} MB/s", stats.throughput_mb_s);
    let speedup_str = match speedup {
        Some(x) => format!("{:.1}x", x),
        None => "-".to_string(),
    };
    let share_str = match share {
        Some(x) => format!("{:.1} %", x * 100.0),
        None => "-".to_string(),
    };

    println!(
        "{:<8} {:<10} {:>14} {:>14} {:>16} {:>10} {:>11}",
        size_label, method, avg, p99, throughput, speedup_str, share_str
    );
}

fn main() -> io::Result<()> {
    println!("=== Aegis Agentic Fabric — Benchmark: Zero-Copy vs TCP över flera payload-storlekar ===");
    println!();
    println!(
        "{:<8} {:<10} {:>14} {:>14} {:>16} {:>10} {:>11}",
        "Storlek", "Metod", "Avg", "p99", "Throughput", "Snabbare", "Skrivandel"
    );
    println!("{}", "-".repeat(90));

    for size in payload_sizes() {
        let bytes_per_iteration = size.array_len * std::mem::size_of::<f64>();

        print!(
            "[{}] Kör Zero-Copy ({} mätta varv + 1 warm-up)... ",
            size.label, size.iterations
        );
        io::stdout().flush()?;
        let shm_samples = run_method(
            &sibling_binary("shm_producer"),
            &sibling_binary("shm_consumer"),
            size.array_len,
            size.iterations,
            &[],
        )?;
        let shm_stats = compute_stats(&mut totals(&shm_samples), bytes_per_iteration);
        let shm_share = write_share(&shm_samples);
        println!("klar.");

        print!(
            "[{}] Kör ZC spin ({} mätta varv + 1 warm-up)... ",
            size.label, size.iterations
        );
        io::stdout().flush()?;
        let spin_samples = run_method(
            &sibling_binary("shm_producer"),
            &sibling_binary("shm_consumer"),
            size.array_len,
            size.iterations,
            &["spin"],
        )?;
        let spin_stats = compute_stats(&mut totals(&spin_samples), bytes_per_iteration);
        let spin_share = write_share(&spin_samples);
        println!("klar.");

        print!(
            "[{}] Kör TCP ({} mätta varv + 1 warm-up)... ",
            size.label, size.iterations
        );
        io::stdout().flush()?;
        let tcp_samples = run_method(
            &sibling_binary("tcp_producer"),
            &sibling_binary("tcp_consumer"),
            size.array_len,
            size.iterations,
            &[],
        )?;
        let tcp_stats = compute_stats(&mut totals(&tcp_samples), bytes_per_iteration);
        println!("klar.");

        let speedup_over_tcp = |stats: &Stats| tcp_stats.average.as_secs_f64() / stats.average.as_secs_f64();

        print_row(size.label, "Zero-Copy", &shm_stats, Some(speedup_over_tcp(&shm_stats)), shm_share);
        print_row("", "ZC spin", &spin_stats, Some(speedup_over_tcp(&spin_stats)), spin_share);
        print_row("", "TCP", &tcp_stats, None, None);
    }

    Ok(())
}
