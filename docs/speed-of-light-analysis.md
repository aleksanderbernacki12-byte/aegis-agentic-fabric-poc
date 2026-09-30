# Speed-of-Light-analys: Zero-Copy IPC vs TCP

**Datum:** 2026-09-16
**Status:** PoC Steg 1–3 slutförda och verifierade

## Sammanfattning

Aegis Agentic Fabric-arkitekturen (POSIX-delat minne + `mmap`, se [Steg 1](../steg1-zero-copy-ipc/)) slår en traditionell TCP-baserad överföring (se [Steg 2](../steg2-tcp-baseline/)) med **omkring 1,5x vid 800 KB och 11–12x från 10 MB och uppåt** (medianer över tio körningar, se [mätserien](#upprepad-mätserie-7-körningar-2026-09-20) och [de kompletterande körningarna](#tre-kompletterande-körningar-2026-09-30)). Vid payloads från 10 MB är zero-copy dessutom **inte möjlig att skilja från en ren minnesskrivning** — den ligger på 92–102 % av den uppmätta skrivbandbredden (median över de sju första körningarna), alltså vid sitt eget tak. Fördelen växer fram till omkring 10 MB och planar sedan ut. Under det dominerar handslagets fasta kostnad. Över det dominerar kopieringen: TCP kopierar datan två gånger genom kärnan (user→kernel, kernel→user), zero-copy skriver den en gång, och eftersom båda kostnaderna växer linjärt med datamängden blir kvoten mellan dem ungefär konstant.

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

## Resultat: Zero-Copy vs TCP (enskild körning, 2026-09-16)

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

## Resultat: Speed-of-Light-referens (samma körning)

Ren skrivbandbredd i samma miljö, samma minnesmönster som Producer:

| Storlek | SOL-referens (skrivning) | Zero-Copy uppnått | % av SOL |
|---|---|---|---|
| 800 KB | 28 797,5 MB/s | 12 010,9 MB/s | 41,7 % |
| 10 MB | 29 234,8 MB/s | 24 820,8 MB/s | 84,9 % |
| 100 MB | 29 396,5 MB/s | 26 524,8 MB/s | 90,2 % |
| 500 MB | 29 284,8 MB/s | 25 559,5 MB/s | 87,3 % |

## Upprepad mätserie (7 körningar, 2026-09-20)

Tabellerna ovan är **en** körning. Eftersom både absoluta tal och kvoter visade sig variera kraftigt mellan körtillfällen (se fynd 18 i [robustness-findings.md](robustness-findings.md)) kördes hela sviten sju gånger i följd, med SOL-taket mätt omedelbart före varje benchmark. Samma låsta container (`rust:1.98.1`), samma maskin.

| Storlek | Hastighetsfördel: median (spann) | Zero-Copy MB/s: median (spann) | Andel av uppmätt skrivbandbredd: median (spann) |
|---|---|---|---|
| 800 KB | **1,5x** (1,4–1,7) | 20 491 (19 517–22 472) | 42 % (39–67) |
| 10 MB | **9,8x** (8,3–12,5) | 43 584 (34 718–44 807) | 92 % (88–100) |
| 100 MB | **10,7x** (9,7–11,9) | 45 648 (40 502–48 796) | 99 % (85–124) |
| 500 MB | **14,1x** (9,8–18,9) | 46 401 (33 275–48 632) | 102 % (68–160) |

Hastighetsfördel per körning, för den som vill se spridningen rå:

| Storlek | Körning 1–7 |
|---|---|
| 800 KB | 1,7 · 1,5 · 1,4 · 1,5 · 1,7 · 1,4 · 1,4 |
| 10 MB | 10,7 · 12,5 · 9,8 · 11,5 · 9,3 · 8,3 · 9,6 |
| 100 MB | 9,7 · 11,9 · 10,6 · 11,5 · 11,6 · 10,7 · 10,0 |
| 500 MB | 17,1 · 15,3 · 18,9 · 11,8 · 14,1 · 11,1 · 9,8 |

Tre saker följer av serien:

1. **Medianerna ligger nära de ursprungliga siffrorna.** 14,1x vid 500 MB mot 14,4x i den enskilda körningen. Det tidigare talet var alltså inte fel, men det presenterades utan spridning, och spridningen är stor: 9,8–18,9x vid samma storlek.
2. **Zero-copy når sitt tak vid ≥10 MB.** Medianandelen är 92–102 % av en ren skrivloop. Tidigare formulerades detta som 85–90 %; den försiktigare siffran kom från en enskild körning.
3. **SOL-kvoten är ingen hård gräns som den mäts här.** Enskilda körningar hamnar över 100 % (upp till 160 % vid 500 MB), vilket betyder att referensen och mätningen inte är tillräckligt samstämmiga för att citeras som en exakt procentsats. Rätt slutsats är kvalitativ: *från 10 MB och uppåt kostar zero-copy ungefär vad det kostar att skriva datan en gång, vilket är det teoretiska golvet.* Att få ett procenttal som håller streck kräver en mätvärd där bägge körs under kontrollerade förhållanden, inte en bärbar dator med annat igång.

## Tre kompletterande körningar (2026-09-30)

Sviten kördes om tre gånger via `scripts/reproduce.sh`, med oförändrad mätkod sedan mätserien. Körning 8 och 9 gick i följd. Körning 10 gick cirka 45 minuter senare, som verifiering av att skriptet sparar rådata; den enda ändringen var i skriptet, därav `-dirty` i filen. Rådata för alla tre finns i [matningar/](../matningar/).

| Storlek | Fördel: körning 8 · 9 · 10 | Andel av tak: körning 8 · 9 · 10 |
|---|---|---|
| 800 KB | 1,8x · 1,5x · 0,8x | 44 % · 54 % · 29 % |
| 10 MB | 12,6x · 11,3x · 12,6x | 82 % · 91 % · 250 % |
| 100 MB | 12,6x · 13,3x · 13,5x | 104 % · 97 % · 283 % |
| 500 MB | 7,8x · 11,8x · 11,7x | 74 % · 106 % · 243 % |

Körning 8 och 10 var störda, på olika sätt. I körning 8 var Zero-Copys p99 vid 500 MB 261 ms, mot 29 ms i körning 9, och taket bara 17 GB/s. I körning 10 föll taket till 8,6–10,7 GB/s från 10 MB och uppåt medan zero-copy låg kvar på 21–29 GB/s, så kvoten hamnade på 243–283 %, långt över tidigare högsta 160 %. Vid 800 KB var zero-copy dessutom långsammare än TCP: 0,8x, med p99 535 µs mot 66 µs i körning 9.

Värdlasten mättes inte, så orsaken är en hypotes: annan last på maskinen, samma mönster som i fynd 18. Båda körningarna tas ändå med, eftersom att sortera bort körningar i efterhand vore att välja siffror.

Absoluta tal skiljer sig också från mätserien: taket låg i dag på 8,6–29 GB/s, mot omkring 45 GB/s 2026-09-20 (härlett ur Zero-Copy-medianerna och andelarna ovan). Det är variationen mellan körtillfällen från fynd 18, inte en förändring i koden. Hastighetsfördelen är en kvot och påverkas mindre, men andelen av taket och alla MB/s-tal ska bara jämföras inom samma körning.

**Hastighetsfördel över alla tio körningar:**

| Storlek | Median (spann) | Körning 1–10 |
|---|---|---|
| 800 KB | **1,5x** (0,8–1,8) | 1,7 · 1,5 · 1,4 · 1,5 · 1,7 · 1,4 · 1,4 · 1,8 · 1,5 · 0,8 |
| 10 MB | **11,0x** (8,3–12,6) | 10,7 · 12,5 · 9,8 · 11,5 · 9,3 · 8,3 · 9,6 · 12,6 · 11,3 · 12,6 |
| 100 MB | **11,6x** (9,7–13,5) | 9,7 · 11,9 · 10,6 · 11,5 · 11,6 · 10,7 · 10,0 · 12,6 · 13,3 · 13,5 |
| 500 MB | **11,8x** (7,8–18,9) | 17,1 · 15,3 · 18,9 · 11,8 · 14,1 · 11,1 · 9,8 · 7,8 · 11,8 · 11,7 |

Från 10 MB och uppåt planar fördelen ut kring 11–12x. Medianen vid 500 MB sjönk från 14,1x i mätserien till 11,8x och ligger nu i linje med 10 och 100 MB.

Vid 800 KB är medianen oförändrad, 1,5x, men spannet går nu ner till 0,8x: vid så korta överföringar kan last från resten av maskinen vända resultatet.

Körning 10 visar också att taket kan mätas helt fel i en störd körning. Det stärker slutsatsen från mätserien att andelen av taket är kvalitativ och inte en procentsats att citera. Andelen per körning sparades inte för körning 1–7, så den medianen kan inte räknas om.

## Insikter

1. **Vid små payloads (800 KB) dominerar handslags-overheaden, inte kopieringskostnaden.** Båda metoderna gör en tur-och-retur med jämförbar syscall-kostnad (futex för semaforer, socket-syscalls för TCP), så skillnaden är bara 1,4x och zero-copy utnyttjar bara 42 % av sitt eget SOL-tak. I en störd körning (körning 10) var zero-copy där till och med långsammare än TCP, 0,8x.
2. **Från 10 MB och uppåt dominerar kopieringen, och fördelen planar ut.** TCP kopierar datan två gånger genom kärnan, zero-copy skriver den en gång (ren minnesskrivning). Båda kostnaderna växer linjärt med datastorleken, så kvoten mellan dem blir ungefär konstant: omkring 11–12x (median över tio körningar: 11,0x, 11,6x och 11,8x vid 10, 100 och 500 MB).
3. **Zero-copy-mekanismen i sig är nära optimal** (92–102 % av uppmätt SOL vid realistiska storlekar, median över sju körningar) — resterande gap är semaforernas syscall-overhead, inte en arkitektonisk begränsning. Det finns med andra ord inte mycket kvar att vinna på mjukvarusidan inom den här designen; nästa vinst måste komma från att eliminera syscall-overheaden helt (t.ex. busy-polling, io_uring, eller — i linje med nästa fas av projektet — hårdvarunära synkronisering).
4. **TCP:s genomströmning planar ut (~2 200–2 300 MB/s) och blir t.o.m. mer instabil vid 500 MB** (p99 mer än dubbelt så hög som snittet) — ett tecken på buffertbegränsningar och schemaläggningsjitter i nätverksstacken som inte finns i den mycket enklare zero-copy-vägen.

## Kända begränsningar i denna mätning

- **Virtualiserad miljö** (Docker Desktop-VM på Apple Silicon), inte bare-metal målhårdvara — absoluta tal är interna referenspunkter, inte hårdvaruspecifikationer.
- **Stora variationer mellan körtillfällen** — hastighetsfördelen vid 500 MB varierade mellan 7,8x och 18,9x över tio körningar på samma maskin med oförändrad kod. Enskilda tal från en enskild körning säger därför lite; använd medianerna och ange spannet.
- **p99 vid 500 MB är brusig** (bara 50 mätta varv ger ett osäkert percentil-estimat) — bekräftat tillräckligt för att visa trenden, men bör inte citeras som en exakt tail-latenssiffra.
- **Loopback-TCP, inte ett verkligt nätverk** — en riktig nätverkslänk (Ethernet/5G) hade adderat ytterligare latens ovanpå kopieringskostnaden, vilket bara hade förstärkt zero-copy-fördelen.
- **Enkeltrådad, en Producer/Consumer-relation** — inget testat kring samtidiga läsare/skrivare eller flera agenter, vilket blir relevant för en verklig multi-agent-fabric.

## Nästa steg

Denna mjukvaru-PoC visar att zero-copy-arkitekturen är sund och redan nära sitt eget prestandatak i user-space. Nästa fas (se [kontextdokument.md](../kontextdokument.md), begränsning: inget kernel-/hypervisor-/hårdvarusimulator-arbete förrän user-space-testerna är avklarade — vilket de nu är) är att flytta mekanismen till kisel-/firmwarenivå (Arm CCA, Confidential Shared Memory), vilket kräver hårdvaruexpertis utöver vad som går att generera från öppen träningsdata idag.

## Rådata och körbara artefakter

- Full benchmark-svit: [steg3-benchmarking/](../steg3-benchmarking/) (`cargo run --release --bin benchmark`)
- SOL-referens: [steg3-benchmarking/src/bin/sol_reference.rs](../steg3-benchmarking/src/bin/sol_reference.rs) (`cargo run --release --bin sol_reference`)
- Rådata per mätkörning: [matningar/](../matningar/), en fil per körning med commit och miljö. `scripts/reproduce.sh` sparar dit automatiskt. Körning 8 och 9 (2026-09-30) finns där; körning 1–7 och den enskilda körningen 2026-09-16 sparades bara som sammanfattningarna ovan.
