//! Steg 3: Benchmark-orkestrator. Spawnar Producer/Consumer-paren för
//! både Zero-Copy (delat minne) och TCP som riktiga child-processer -
//! samma minnesisolering och nätverksöverföring som i Steg 1 och 2 - för
//! varje payload-storlek i `payload_sizes()`, samlar in per-varvs-
//! latenser och skriver ut en jämförande tabell.

use aegis_benchmarking::{compute_stats, payload_sizes, run_method, Stats};
use std::io::{self, Write};
use std::path::PathBuf;

/// Hittar en syskon-binär i samma target-katalog som denna körbara fil,
/// t.ex. target/release/shm_producer bredvid target/release/benchmark.
fn sibling_binary(name: &str) -> PathBuf {
    let mut path = std::env::current_exe().expect("kunde inte slå upp egen körbar fil");
    path.set_file_name(name);
    path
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
        let mut shm_latencies = run_method(
            &sibling_binary("shm_producer"),
            &sibling_binary("shm_consumer"),
            size.array_len,
            size.iterations,
        )?;
        let shm_stats = compute_stats(&mut shm_latencies, bytes_per_iteration);
        println!("klar.");

        print!(
            "[{}] Kör TCP ({} mätta varv + 1 warm-up)... ",
            size.label, size.iterations
        );
        io::stdout().flush()?;
        let mut tcp_latencies = run_method(
            &sibling_binary("tcp_producer"),
            &sibling_binary("tcp_consumer"),
            size.array_len,
            size.iterations,
        )?;
        let tcp_stats = compute_stats(&mut tcp_latencies, bytes_per_iteration);
        println!("klar.");

        let speedup = tcp_stats.average.as_secs_f64() / shm_stats.average.as_secs_f64();

        print_row(size.label, "Zero-Copy", &shm_stats, Some(speedup));
        print_row("", "TCP", &tcp_stats, None);
    }

    Ok(())
}
