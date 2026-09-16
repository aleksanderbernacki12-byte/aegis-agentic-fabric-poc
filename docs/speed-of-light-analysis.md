# Speed-of-Light-analys: Zero-Copy IPC vs TCP

**Datum:** 2026-09-16
**Status:** PoC Steg 1–3 slutförda och verifierade

## Sammanfattning

Aegis Agentic Fabric-arkitekturen (POSIX-delat minne + `mmap`, se [Steg 1](../steg1-zero-copy-ipc/)) slår en traditionell TCP-baserad överföring (se [Steg 2](../steg2-tcp-baseline/)) med **1,4x till 14,4x**, beroende på datastorlek, och når **85–90 % av den uppmätta fysiska skriv-bandbredden** i testmiljön vid payloads från 10 MB och uppåt. Gapet mot TCP växer med datastorleken eftersom TCP:s dubbla kärnkopiering (user→kernel, kernel→user) är en kostnad som skalar linjärt med datamängden, medan zero-copy helt saknar den kostnaden.

## Testmiljö

| | |
|---|---|
| Värd | MacBook (Apple Silicon, arm64), Docker Desktop |
| Container | `rust:latest`, Linux 6.12.76-linuxkit (LinuxKit-VM), aarch64, 8 vCPU |
| Rust | rustc 1.98.1, `--release`, `opt-level = 3`, `lto = true` |
| Nätverk | TCP över loopback (`127.0.0.1`), `TCP_NODELAY` aktiverat |
| Delat minne | `--ipc=host` (relevant först vid separata containrar, se nedan) |

**Viktig begränsning:** detta är en virtualiserad utvecklingsmiljö, inte målplattformens bare-metal-hårdvara (t.ex. en Arm-baserad SoC i en Axis-kamera eller Ericsson-basstation). Alla absoluta MB/s-tal nedan är giltiga *inom den här miljön* för att jämföra metoderna mot varandra, men ska **inte** citeras som en hårdvaruspecifikation. En produktionsgrad SOL-siffra kräver en bare-metal-mätning på faktisk målhårdvara.

## Metodik

- **Payload:** array av `f64` (8 byte/element), samma deterministiska testmönster (`i as f64 * 1.5`) i alla tester, validerat vid varje varv.
- **Synkronisering:** namngivna POSIX-semaforer (zero-copy) respektive samma uppkopplade TCP-socket (baseline) — se [kontextdokument.md](../kontextdokument.md) och tidigare konversation för designmotivering.
- **Mätmetod:** varje varv mäts som en fullständig tur-och-retur (`Instant` i Producer-processen: skicka → vänta på 1-byte-kvittens från Consumer). `Instant` är inte portabelt mellan två separata OS-processer, så en tur-och-retur-mätning från en enda process är den korrekta tekniken (samma princip som `ping`).
- **Warm-up:** ett extra, omätt varv per metod/storlek innan mätningen startar, för att undvika att första skrivningens page faults (färsk `mmap`) snedvrider resultatet — särskilt viktigt vid stora payloads med få varv.
- **Process-isolering bevarad:** Producer och Consumer körs som riktiga, separata OS-processer för båda metoderna (inte trådar) — annars hade "zero-copy" inte testat något verkligt.
- **SOL-referens:** en fristående mikrobenchmark (`sol_reference.rs`) som medvetet replikerar exakt samma minnesåtkomstmönster som Producer (beräkna och skriva, inget källminne läses) — en generisk `memcpy`-baserad referens hade undervärderat taket med ~2x eftersom en kopiering både läser och skriver.

## Resultat: Zero-Copy vs TCP

| Storlek | Metod | Avg latens | p99 latens | Throughput | Zero-Copy snabbare |
|---|---|---|---|---|---|
| 800 KB | Zero-Copy | 66,6 µs | 79,4 µs | 12 010,9 MB/s | **1,4x** |
| | TCP | 94,8 µs | 120,3 µs | 8 440,9 MB/s | – |
| 10 MB | Zero-Copy | 402,9 µs | 466,2 µs | 24 820,8 MB/s | **11,4x** |
| | TCP | 4,592 ms | 6,010 ms | 2 177,7 MB/s | – |
| 100 MB | Zero-Copy | 3,770 ms | 4,113 ms | 26 524,8 MB/s | **11,5x** |
| | TCP | 43,489 ms | 48,300 ms | 2 299,4 MB/s | – |
| 500 MB | Zero-Copy | 19,562 ms | 32,471 ms | 25 559,5 MB/s | **14,4x** |
| | TCP | 281,899 ms | 712,782 ms | 1 773,7 MB/s | – |

Iterationer: 10 000 (800 KB), 2 000 (10 MB), 200 (100 MB), 50 (500 MB) — skalat ner för att hålla total körtid rimlig, se motivering i `steg3-benchmarking/src/lib.rs`.

## Resultat: Speed-of-Light-referens

Ren skrivbandbredd i samma miljö, samma minnesmönster som Producer:

| Storlek | SOL-referens (skrivning) | Zero-Copy uppnått | % av SOL |
|---|---|---|---|
| 800 KB | 28 797,5 MB/s | 12 010,9 MB/s | 41,7 % |
| 10 MB | 29 234,8 MB/s | 24 820,8 MB/s | 84,9 % |
| 100 MB | 29 396,5 MB/s | 26 524,8 MB/s | 90,2 % |
| 500 MB | 29 284,8 MB/s | 25 559,5 MB/s | 87,3 % |

## Insikter

1. **Vid små payloads (800 KB) dominerar handslags-overheaden, inte kopieringskostnaden.** Båda metoderna gör en tur-och-retur med jämförbar syscall-kostnad (futex för semaforer, socket-syscalls för TCP), så skillnaden är bara 1,4x och zero-copy utnyttjar bara 42 % av sitt eget SOL-tak.
2. **Från 10 MB och uppåt dominerar TCP:s dubbla kärnkopiering**, och den kostnaden skalar linjärt med datastorleken medan zero-copy-kostnaden i praktiken är konstant per byte (ren minnesskrivning). Det är därför hastighetsfördelen växer till 11–14x.
3. **Zero-copy-mekanismen i sig är nära optimal** (85–90 % av uppmätt SOL vid realistiska storlekar) — resterande gap är semaforernas syscall-overhead, inte en arkitektonisk begränsning. Det finns med andra ord inte mycket kvar att vinna på mjukvarusidan inom den här designen; nästa vinst måste komma från att eliminera syscall-overheaden helt (t.ex. busy-polling, io_uring, eller — i linje med nästa fas av projektet — hårdvarunära synkronisering).
4. **TCP:s genomströmning planar ut (~2 200–2 300 MB/s) och blir t.o.m. mer instabil vid 500 MB** (p99 mer än dubbelt så hög som snittet) — ett tecken på buffertbegränsningar och schemaläggningsjitter i nätverksstacken som inte finns i den mycket enklare zero-copy-vägen.

## Kända begränsningar i denna mätning

- **Virtualiserad miljö** (Docker Desktop-VM på Apple Silicon), inte bare-metal målhårdvara — absoluta tal är interna referenspunkter, inte hårdvaruspecifikationer.
- **p99 vid 500 MB är brusig** (bara 50 mätta varv ger ett osäkert percentil-estimat) — bekräftat tillräckligt för att visa trenden, men bör inte citeras som en exakt tail-latenssiffra.
- **Loopback-TCP, inte ett verkligt nätverk** — en riktig nätverkslänk (Ethernet/5G) hade adderat ytterligare latens ovanpå kopieringskostnaden, vilket bara hade förstärkt zero-copy-fördelen.
- **Enkeltrådad, en Producer/Consumer-relation** — inget testat kring samtidiga läsare/skrivare eller flera agenter, vilket blir relevant för en verklig multi-agent-fabric.

## Nästa steg

Denna mjukvaru-PoC visar att zero-copy-arkitekturen är sund och redan nära sitt eget prestandatak i user-space. Nästa fas (se [kontextdokument.md](../kontextdokument.md), begränsning: inget kernel-/hypervisor-/hårdvarusimulator-arbete förrän user-space-testerna är avklarade — vilket de nu är) är att flytta mekanismen till kisel-/firmwarenivå (Arm CCA, Confidential Shared Memory), vilket kräver hårdvaruexpertis utöver vad som går att generera från öppen träningsdata idag.

## Rådata och körbara artefakter

- Full benchmark-svit: [steg3-benchmarking/](../steg3-benchmarking/) (`cargo run --release --bin benchmark`)
- SOL-referens: [steg3-benchmarking/src/bin/sol_reference.rs](../steg3-benchmarking/src/bin/sol_reference.rs) (`cargo run --release --bin sol_reference`)
- Terminalloggar från körningarna ovan finns i denna konversations historik (2026-09-16).
