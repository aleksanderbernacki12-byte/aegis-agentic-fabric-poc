//! Delade definitioner mellan Producer och Consumer i TCP-baseline.
//! Ren standardbibliotekskod - inga tredjepartsberoenden, för att hålla
//! jämförelsen mot Steg 1 (delat minne) så rättvis som möjligt.

pub const ARRAY_LEN: usize = 100_000;
pub const ADDR: &str = "127.0.0.1:9001";

/// Tolkar en `f64`-slice som rå bytes utan att konvertera element för
/// element - en enda `write_all` kan då skicka hela bufferten i ett svep.
/// Korrekt här eftersom Producer och Consumer körs på samma maskin/
/// arkitektur (samma endianness); vid överföring mellan olika arkitekturer
/// hade explicit `to_le_bytes`/`from_le_bytes`-konvertering behövts istället.
pub fn as_bytes(values: &[f64]) -> &[u8] {
    unsafe {
        std::slice::from_raw_parts(
            values.as_ptr() as *const u8,
            values.len() * std::mem::size_of::<f64>(),
        )
    }
}

pub fn as_bytes_mut(values: &mut [f64]) -> &mut [u8] {
    unsafe {
        std::slice::from_raw_parts_mut(
            values.as_mut_ptr() as *mut u8,
            values.len() * std::mem::size_of::<f64>(),
        )
    }
}
