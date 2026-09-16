//! Speed-of-Light-referens: ren skrivbandbredd i den här miljön
//! (containerns/VM:ns minnessubsystem), som ett praktiskt tak att jämföra
//! IPC-genomströmningen mot.
//!
//! Medvetet skriven för att matcha EXAKT samma minnesmönster som
//! shm_producer.rs faktiskt använder (beräkna `j as f64 * 1.5` och skriv
//! till en buffert - inget separat källminne läses). En generisk
//! `memcpy`/`copy_from_slice`-benchmark hade varit missvisande här: den
//! läser OCH skriver (dubbel minnestrafik) och skulle undervärdera taket
//! med ungefär 2x jämfört med vad Producer faktiskt gör.
//!
//! VIKTIGT: detta är INTE hårdvarans teoretiska DDR-bandbredd (t.ex. från
//! datablad) - det kräver en bare-metal-mätning på målplattformen. Det här
//! är den skrivbandbredd själva minnessubsystemet i den här specifika,
//! virtualiserade miljön faktiskt klarar av, mätt med samma metodik
//! (samma storlekar, samma varv-antal, samma warm-up-princip) som
//! IPC-benchmarken i benchmark.rs.

use std::hint::black_box;
use std::time::Instant;

fn bench_size(array_len: usize, iterations: usize) -> f64 {
    let mut buf = vec![0.0f64; array_len];

    // Ouppvärmd warm-up, samma princip som i shm_producer.rs.
    for (j, slot) in buf.iter_mut().enumerate() {
        *slot = j as f64 * 1.5;
    }

    let start = Instant::now();
    for _ in 0..iterations {
        for (j, slot) in buf.iter_mut().enumerate() {
            *slot = j as f64 * 1.5;
        }
    }
    let elapsed = start.elapsed();

    black_box(&buf);

    let total_bytes = (array_len * std::mem::size_of::<f64>()) as f64 * iterations as f64;
    (total_bytes / 1_000_000.0) / elapsed.as_secs_f64()
}

fn main() {
    // Samma array-längder och varv-antal som payload_sizes() i lib.rs.
    let cases: [(&str, usize, usize); 4] = [
        ("800 KB", 100_000, 10_000),
        ("10 MB", 1_250_000, 2_000),
        ("100 MB", 12_500_000, 200),
        ("500 MB", 62_500_000, 50),
    ];

    println!("=== SOL-referens: ren skrivbandbredd, samma mönster som Producer (denna miljö) ===");
    println!("{:<8} {:>14}", "Storlek", "Bandbredd");
    for (label, array_len, iterations) in cases {
        let mb_s = bench_size(array_len, iterations);
        println!("{:<8} {:>11.1} MB/s", label, mb_s);
    }
}
