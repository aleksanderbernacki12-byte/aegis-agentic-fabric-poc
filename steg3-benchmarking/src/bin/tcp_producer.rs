//! Producer för TCP-mätningen. Binder porten och accepterar Consumer EN
//! gång, kör sedan `iterations + 1` varv över samma uppkopplade socket
//! (varv 0 är en ouppvärmd warm-up, se shm_producer.rs för motivering):
//! skicka hela bufferten -> vänta på en 1-byte-kvittens.

use aegis_benchmarking::{
    accept_with_timeout, as_bytes, expected_value, parse_args, IO_TIMEOUT_SECS, TCP_ADDR,
};
use std::io::{self, Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

fn main() -> io::Result<()> {
    let (array_len, iterations) = parse_args();
    let values: Vec<f64> = (0..array_len).map(expected_value).collect();

    let listener = TcpListener::bind(TCP_ADDR)?;
    println!("READY");
    io::stdout().flush()?;

    // Orkestratorn startar Consumer direkt efter READY, så samma budget som
    // för I/O räcker gott.
    let (mut stream, _) =
        match accept_with_timeout(&listener, Duration::from_secs(IO_TIMEOUT_SECS)) {
            Ok(connection) => connection,
            Err(err) => {
                eprintln!("[tcp_producer] {}", err);
                return Err(err);
            }
        };
    stream.set_nodelay(true)?;
    // Utan dessa blockerar write_all för evigt om Consumer fryser (inte
    // dör) - socket-buffertarna fylls och flödeskontrollen har ingen
    // egen tidsgräns.
    let timeout = Some(Duration::from_secs(IO_TIMEOUT_SECS));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;

    let bytes = as_bytes(&values);
    let mut ack = [0u8; 1];

    let mut latencies = Vec::with_capacity(iterations);
    for i in 0..=iterations {
        let start = Instant::now();

        stream.write_all(bytes)?;
        stream.read_exact(&mut ack)?;

        if i > 0 {
            latencies.push(start.elapsed());
        }
    }

    let mut out = io::stdout().lock();
    for latency in &latencies {
        writeln!(out, "{}", latency.as_nanos())?;
    }

    Ok(())
}
