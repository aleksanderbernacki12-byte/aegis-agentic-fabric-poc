//! Testet spelar Producer sjalvt och skickar medvetet fel innehall.
//! Det ar enda sattet att na Consumers felvag: den riktiga Producern
//! skickar per definition korrekt data.

use aegis_tcp_baseline::{as_bytes, ADDR, ARRAY_LEN};
use std::io::Write;
use std::net::TcpListener;
use std::process::Command;
use std::thread;

/// Bada faserna binder samma port, sa de maste kora efter varandra.
#[test]
fn consumer_skiljer_korrekt_data_fran_trasig() {
    // Fas 1: korrekt monster -> exit 0.
    let listener = TcpListener::bind(ADDR).expect("kunde inte binda ADDR");
    let sandare = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let korrekt: Vec<f64> = (0..ARRAY_LEN).map(|i| i as f64 * 1.5).collect();
        let _ = stream.write_all(as_bytes(&korrekt));
    });
    let output = Command::new(env!("CARGO_BIN_EXE_consumer"))
        .output()
        .expect("kunde inte starta consumer");
    sandare.join().unwrap();
    assert!(
        output.status.success(),
        "korrekt data ska ge exit 0, fick {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    // Fas 2: ratt antal bytes men fel innehall. Consumer laser klart utan
    // I/O-fel - det enda som skiljer ar valideringen, som maste slaa
    // igenom som exit-kod och inte bara som en rad pa stderr.
    let listener = TcpListener::bind(ADDR).expect("kunde inte binda ADDR");
    let sandare = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let trasig = vec![0.0f64; ARRAY_LEN];
        let _ = stream.write_all(as_bytes(&trasig));
    });
    let output = Command::new(env!("CARGO_BIN_EXE_consumer"))
        .output()
        .expect("kunde inte starta consumer");
    sandare.join().unwrap();

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "trasig data ska ge felkod, fick {}",
        output.status
    );
    assert!(
        stderr.contains("MISSLYCKADES"),
        "forvantade valideringsfel pa stderr, fick: {}",
        stderr
    );
}
