//! Delade definitioner mellan Producer och Consumer i TCP-baseline.
//! Ren standardbibliotekskod - inga tredjepartsberoenden, för att hålla
//! jämförelsen mot Steg 1 (delat minne) så rättvis som möjligt.

use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};

pub const ARRAY_LEN: usize = 100_000;
pub const ADDR: &str = "127.0.0.1:9001";

/// Hur länge Producer väntar på att Consumer ska ansluta. Längre än
/// `IO_TIMEOUT_SECS` eftersom steg 2 körs för hand: Consumer startas i en
/// andra terminal, och det ska hinnas med.
pub const ACCEPT_TIMEOUT_SECS: u64 = 60;

/// Timeout på TCP-läsning och -skrivning. TCP upptäcker bara en DÖD
/// motpart (via RST), inte en som står stilla: en fryst motpart fyller
/// socket-buffertarna och får annars `write_all` att blockera för evigt.
pub const IO_TIMEOUT_SECS: u64 = 10;

/// Tolkar en `f64`-slice som rå bytes utan att konvertera element för
/// element - en enda `write_all` kan då skicka hela bufferten i ett svep.
/// Korrekt här eftersom Producer och Consumer körs på samma maskin/
/// arkitektur (samma endianness); vid överföring mellan olika arkitekturer
/// hade explicit `to_le_bytes`/`from_le_bytes`-konvertering behövts istället.
pub fn as_bytes(values: &[f64]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(values.as_ptr() as *const u8, std::mem::size_of_val(values)) }
}

pub fn as_bytes_mut(values: &mut [f64]) -> &mut [u8] {
    let len = std::mem::size_of_val(values);
    unsafe { std::slice::from_raw_parts_mut(values.as_mut_ptr() as *mut u8, len) }
}

/// `accept()` med tidsgräns. `TcpListener` i std saknar en sådan, och utan
/// den väntar Producer för evigt om Consumer aldrig startar. Lämnar
/// `listener` i icke-blockerande läge.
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
