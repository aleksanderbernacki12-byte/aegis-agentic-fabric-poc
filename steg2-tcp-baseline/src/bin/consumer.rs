//! Process B (Consumer): ansluter till Producer över TCP, tar emot den
//! råa binära bufferten, deserialiserar den till ett `f64`-array och
//! validerar första och sista värdet - på exakt samma sätt som i Steg 1.

use aegis_tcp_baseline::{as_bytes_mut, ADDR, ARRAY_LEN, IO_TIMEOUT_SECS};
use std::io::Read;
use std::net::TcpStream;
use std::time::Duration;

fn main() -> std::io::Result<()> {
    println!("[Consumer] Ansluter till Producer på {}...", ADDR);
    let mut stream = match TcpStream::connect(ADDR) {
        Ok(stream) => stream,
        Err(err) => {
            eprintln!("[Consumer] Kunde inte ansluta. Har Producer startats först?");
            return Err(err);
        }
    };
    stream.set_nodelay(true)?;
    let timeout = Some(Duration::from_secs(IO_TIMEOUT_SECS));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;

    let mut values = vec![0.0f64; ARRAY_LEN];
    stream.read_exact(as_bytes_mut(&mut values))?;

    println!("[Consumer] Tog emot och deserialiserade {} flyttal.", ARRAY_LEN);

    let first = values[0];
    let last = values[ARRAY_LEN - 1];
    println!("[Consumer] Första värdet: {}", first);
    println!("[Consumer] Sista värdet:  {}", last);

    let expected_first = 0.0_f64;
    let expected_last = (ARRAY_LEN - 1) as f64 * 1.5;
    if first == expected_first && last == expected_last {
        println!("[Consumer] Validering OK - datan matchar förväntat mönster.");
    } else {
        eprintln!("[Consumer] Validering MISSLYCKADES - oväntade värden.");
        // Felkod, inte bara stderr: ett skript ska kunna skilja en lyckad
        // överföring från en trasig utan att tolka utskrifter.
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "mottagen data matchade inte förväntat mönster",
        ));
    }

    Ok(())
}
