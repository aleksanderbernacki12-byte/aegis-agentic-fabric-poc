# Kontextdokument: Aegis Agentic Fabric - Proof of Concept (PoC)

## 1. Projektöversikt

Aegis Agentic Fabric är en systemarkitektur som ämnar ersätta traditionell nätverksbaserad kommunikation (TCP/IP, serialisering, TLS) mellan AI-agenter med nollkopiering (zero-copy) via delat minne.

Målet med denna Proof of Concept är att belägga prestandavinsten — lägre latens och mindre minnesfotavtryck — och därmed affärsvärdet. Arbetet sker i användarutrymmet (user-space): två processer (Agent A och Agent B) delar oformaterad data via operativsystemets standardfunktioner för delat minne, och resultatet mäts mot traditionell nätverkskommunikation.

Aktuell status, resultat och körinstruktioner finns i [README.md](README.md).

## 2. Avgränsningar och arbetssätt

**Avgränsning:** ingen kod för operativsystemskärnor (kernel), hypervisorer eller hårdvarusimulatorer (som Arm FVP) skrivs förrän user-space-testerna uttryckligen är avklarade.

**Arbetssätt:** iterativt och mätningsdrivet. Felmeddelanden, kompilatorvarningar och benchmark-resultat analyseras systematiskt, och optimeringar prövas mot mätning snarare än mot antaganden.

## 3. Mål för PoC

### Steg 1: Zero-Copy IPC (delat minne)

- Process A (Producer/Agent A) och Process B (Consumer/Agent B).
- POSIX delat minne (`shm_open`, `mmap`) för en gemensam minnesyta.
- En datastruktur som motsvarar en högdimensionell tensor eller KV-cache (stora arrayer av flyttal), som Process A populerar.
- Process B läser och validerar datan utan att serialisera eller kopiera den till sitt eget lokala minne.

### Steg 2: Baseline (traditionell nätverksstack)

- En spegelversion av samma logik, där processerna kommunicerar via TCP-sockets över loopback.
- Process A serialiserar datan och skickar den; Process B tar emot och deserialiserar.

### Steg 3: Benchmarking

Ett ramverk som mäter och jämför steg 1 mot steg 2 avseende:

- Latens från att data är redo i A tills den är inläst och analyserbar i B.
- Genomströmning och CPU-cykler.
- Effektivitet, definierad som uppmätt genomströmning i relation till kommunikationskanalens teoretiska maxprestanda.

## 4. Tekniska riktlinjer

- **Språk:** Rust (föredras för minnessäkerhet och modern IPC-hantering) eller modern C++ (C++17/20).
- **Miljö:** Linux (POSIX-standard).
- **Beroenden:** tunga tredjepartsbibliotek undviks för grundläggande IPC. Koden hålls nära operativsystemets standard-API:er, för rättvisa mätningar.
- **Robusthet:** strikt felhantering för minnesallokering, resursfrigörelse (cleanup/unmap) och synkronisering över processgränser.
