//! Consumer för TCP-mätningen. Ansluter EN gång, kör sedan
//! `iterations + 1` varv (varv 0 är Producers ouppvärmda warm-up): ta
//! emot bufferten, validera första/sista värdet, skicka en 1-byte-
//! kvittens tillbaka på samma socket.

use aegis_benchmarking::{as_bytes_mut, expected_value, parse_args, IO_TIMEOUT_SECS, TCP_ADDR};
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

fn main() -> io::Result<()> {
    let (array_len, iterations) = parse_args();

    let mut stream = match TcpStream::connect(TCP_ADDR) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!("[tcp_consumer] Kunde inte ansluta. Har Producer startats först?");
            return Err(err);
        }
    };
    stream.set_nodelay(true)?;
    let timeout = Some(Duration::from_secs(IO_TIMEOUT_SECS));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;

    let mut values = vec![0.0f64; array_len];
    let mut mismatches = 0u32;

    for _ in 0..=iterations {
        stream.read_exact(as_bytes_mut(&mut values))?;

        if values[0] != expected_value(0) || values[array_len - 1] != expected_value(array_len - 1)
        {
            mismatches += 1;
        }

        stream.write_all(&[1u8])?;
    }

    // Samma resonemang som i shm_consumer: en körning där datan inte kom
    // fram korrekt får inte rapporteras som lyckad.
    if mismatches > 0 {
        eprintln!(
            "[tcp_consumer] {} av {} varv hade valideringsfel - datan kom inte fram korrekt.",
            mismatches,
            iterations + 1
        );
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "validering misslyckades",
        ));
    }

    Ok(())
}
