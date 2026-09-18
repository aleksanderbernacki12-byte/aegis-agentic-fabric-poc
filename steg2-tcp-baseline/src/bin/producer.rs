//! Process A (Producer): genererar samma dataset som i Steg 1, lyssnar på
//! en TCP-socket och skickar datan som en rå binär buffert så fort
//! Consumer ansluter.

use aegis_tcp_baseline::{
    accept_with_timeout, as_bytes, ACCEPT_TIMEOUT_SECS, ADDR, ARRAY_LEN, IO_TIMEOUT_SECS,
};
use std::io::Write;
use std::net::TcpListener;
use std::time::Duration;

fn main() -> std::io::Result<()> {
    println!("[Producer] Genererar {} flyttal...", ARRAY_LEN);
    let values: Vec<f64> = (0..ARRAY_LEN).map(|i| i as f64 * 1.5).collect();

    let listener = TcpListener::bind(ADDR)?;
    println!(
        "[Producer] Lyssnar på {}. Väntar på att Consumer ansluter (max {} s)...",
        ADDR, ACCEPT_TIMEOUT_SECS
    );

    let (mut stream, peer) =
        match accept_with_timeout(&listener, Duration::from_secs(ACCEPT_TIMEOUT_SECS)) {
            Ok(connection) => connection,
            Err(err) => {
                eprintln!("[Producer] {}. Starta Consumer i en andra terminal medan Producer väntar.", err);
                return Err(err);
            }
        };
    println!("[Producer] Consumer anslöt från {}.", peer);

    // Stänger av Nagle's algoritm. Annars kan OS:et buffra vår (relativt
    // stora, engångs-) write i väntan på fler paket att slå ihop den med,
    // vilket annars skulle lägga till onödig, ojämn latens.
    stream.set_nodelay(true)?;
    // Skyddar mot en fryst (inte död) motpart, som annars låser
    // write_all för evigt när socket-buffertarna fyllts.
    let timeout = Some(Duration::from_secs(IO_TIMEOUT_SECS));
    stream.set_read_timeout(timeout)?;
    stream.set_write_timeout(timeout)?;

    let bytes = as_bytes(&values);
    stream.write_all(bytes)?;
    stream.flush()?;

    println!(
        "[Producer] Skickade {} bytes ({} flyttal, serialiserade som rå binär buffert).",
        bytes.len(),
        ARRAY_LEN
    );

    Ok(())
}
