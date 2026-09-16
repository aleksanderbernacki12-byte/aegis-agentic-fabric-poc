//! Consumer för TCP-mätningen. Ansluter EN gång, kör sedan
//! `iterations + 1` varv (varv 0 är Producers ouppvärmda warm-up): ta
//! emot bufferten, validera första/sista värdet, skicka en 1-byte-
//! kvittens tillbaka på samma socket.

use aegis_benchmarking::{as_bytes_mut, expected_value, parse_args, TCP_ADDR};
use std::io::{Read, Write};
use std::net::TcpStream;

fn main() -> std::io::Result<()> {
    let (array_len, iterations) = parse_args();

    let mut stream = match TcpStream::connect(TCP_ADDR) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!("[tcp_consumer] Kunde inte ansluta. Har Producer startats först?");
            return Err(err);
        }
    };
    stream.set_nodelay(true)?;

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

    if mismatches > 0 {
        eprintln!(
            "[tcp_consumer] VARNING: {} av {} varv hade valideringsfel.",
            mismatches,
            iterations + 1
        );
    }

    Ok(())
}
