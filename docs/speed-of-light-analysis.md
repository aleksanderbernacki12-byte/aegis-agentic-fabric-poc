# Speed-of-Light-analys: Zero-Copy IPC vs TCP

**Datum:** 2026-09-16
**Status:** PoC Steg 1–3 slutförda och verifierade

## Sammanfattning

Aegis Agentic Fabric-arkitekturen (POSIX-delat minne + `mmap`, se [Steg 1](../steg1-zero-copy-ipc/)) slår en traditionell TCP-baserad överföring (se [Steg 2](../steg2-tcp-baseline/)) med **omkring 1,5x vid 800 KB och 12–13x från 10 MB och uppåt** (medianer över 24 körningar, se [mätserien](#upprepad-mätserie-7-körningar-2026-09-20), [de kompletterande körningarna](#tre-kompletterande-körningar-2026-09-30), [skrivandelen](#skrivandel-mätt-i-samma-varv-2026-10-01) och [spin-handslaget](#spin-handslag-2026-10-01)). Med spin-handslag i stället för semaforer halveras varvet vid 800 KB (2,2x), och skrivningen blir 99 % av det. Vid payloads från 100 MB är zero-copy dessutom **inte möjlig att skilja från en ren minnesskrivning**: skrivloopen står för 99–100 % av varvet, mätt i samma varv (91 % vid 10 MB). Det är sitt eget tak. Fördelen växer fram till omkring 10 MB och planar sedan ut. Under det dominerar handslagets fasta kostnad. Över det dominerar kopieringen: TCP kopierar datan två gånger genom kärnan (user→kernel, kernel→user), zero-copy skriver den en gång, och eftersom båda kostnaderna växer linjärt med datamängden blir kvoten mellan dem ungefär konstant.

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
- **SOL-referens:** en fristående mikrobenchmark (`sol_reference.rs`) som medvetet replikerar exakt samma minnesåtkomstmönster som Producer (beräkna och skriva, inget källminne läses) — en generisk `memcpy`-baserad referens hade undervärderat taket med ~2x eftersom en kopiering både läser och skriver. Används sedan 2026-10-01 bara som fristående kontroll.
- **Skrivandel (sedan 2026-10-01):** Producer tar tid på skrivloopen inuti varje varv. Andelen = median(skrivtid) / median(hela varvet), från samma varv, så taket och överföringen mäts samtidigt.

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

## Skrivandel mätt i samma varv (2026-10-01)

Fynd 18 är åtgärdat i koden (commit `9e4bca8`). Producer tar nu också tid på sin skrivloop inuti varje varv, och skrivandelen är median(skrivtid) / median(hela varvet) över samma varv. Taket och överföringen mäts alltså i samma ögonblick, så en störning slår mot båda och kvoten kan inte gå över 100 %. Den ersätter andelen av `sol_reference`-taket, som mättes i en separat process upp till tio minuter före 500 MB-mätningen. `sol_reference` körs kvar som fristående kontroll.

Sju körningar i följd (körning 11–17), samma container och maskin, rådata i [matningar/](../matningar/):

| Storlek | Skrivandel: median (spann) | Gamla metoden, samma körningar |
|---|---|---|
| 800 KB | **45,7 %** (45,2–46,4) | 42–55 % |
| 10 MB | **91,2 %** (91,0–94,3) | 78–197 % |
| 100 MB | **98,9 %** (98,5–99,0) | 97–123 % |
| 500 MB | **99,7 %** (99,5–99,7) | 62–138 % |

Spannet krymper från över 70 procentenheter till under 4. Vid 800 KB tar handslaget, två semaforoperationer och att väcka Consumer, mer än halva varvet. Från 100 MB är varvet i praktiken bara skrivningen. Det som tidigare var en slutsats ur en osäker kvot är nu en direkt mätning.

Den nya andelen går inte att jämföra rakt av med 92–102 % från mätserien 2026-09-20: den mäter skrivloopens andel av varvet, inte bandbredd mot en separat skrivloop.

**Hastighetsfördel över alla 17 körningar** (mäts på samma sätt som förut, så serierna går att slå ihop):

| Storlek | Median (spann) | Körning 11–17 |
|---|---|---|
| 800 KB | **1,5x** (0,8–1,8) | 1,5 · 1,4 · 1,5 · 1,4 · 1,4 · 1,5 · 1,5 |
| 10 MB | **12,0x** (8,3–15,1) | 14,8 · 12,0 · 12,0 · 15,1 · 14,3 · 14,7 · 14,1 |
| 100 MB | **11,9x** (8,9–14,8) | 13,7 · 11,9 · 9,7 · 8,9 · 12,3 · 14,8 · 12,5 |
| 500 MB | **13,0x** (7,7–18,9) | 14,2 · 15,3 · 13,0 · 7,7 · 13,1 · 10,2 · 13,1 |

Körning 1–10 finns i tabellerna ovan. Fördelen planar fortfarande ut från 10 MB, nu kring 12–13x. Värdlasten låg på 1,7–5,7 (1 min) under serien; körning 14, med lägst fördel vid 500 MB (7,7x), startade vid 3,8 och slutade vid 5,7.

## Spin-handslag (2026-10-01)

Vid 800 KB var handslaget mer än halva varvet: två semaforoperationer och att väcka den väntande processen. Sedan commit `8fcdbe9` kan shm-binärerna i stället turas om via två atomiska räknare först i det delade minnet, var och en på en egen 128-byteslinje, som båda sidor snurrar på. Handslaget gör då inga systemanrop alls. Tidsgränsen är densamma, 10 s. Benchmarken kör spinläget som en egen rad ("ZC spin") bredvid semaforvägen, mot samma TCP-körning.

Sju körningar i följd (körning 18–24), rådata i [matningar/](../matningar/):

| Storlek | Varv: semaforer → spin (median) | Spin snabbare än semaforer: median (spann) | Skrivandel: semaforer → spin |
|---|---|---|---|
| 800 KB | 59,4 µs → 27,4 µs | **2,17x** (1,98–2,26) | 45,9 % → 99,2 % |
| 10 MB | 379 µs → 344 µs | 1,10x (1,09–1,30) | 91,2 % → 99,9 % |
| 100 MB | 3,63 ms → 3,80 ms | 1,01x (0,87–1,04) | 98,8 % → 100,0 % |
| 500 MB | 22,1 ms → 18,3 ms | 1,23x (0,94–1,48) | 99,7 % → 100,0 % |

Vid 800 KB halveras varvet, och skrivningen blir 99 % av det: handslaget är i praktiken borta. Från 100 MB gör spin ingen säker skillnad, eftersom handslaget redan var en försumbar del av varvet. Skillnaden vid 500 MB har ett spann som går under 1,0x och ska inte läsas som en vinst.

Två förbehåll gäller:

- **Spin kostar CPU.** Båda sidor snurrar på en kärna medan de väntar. Vid 800 KB är det några mikrosekunder per varv; vid 500 MB snurrar Consumer i omkring 18 ms per varv. Semaforvägen sover i stället.
- **Jämför spin med semaforer, inte med TCP.** TCP-baslinjen väntar blockerande och har ingen motsvarande optimering (t.ex. `SO_BUSY_POLL`). Spin mot TCP vid 800 KB blev 3,2x (3,0–4,2), men den siffran blandar ihop transporten med väntesättet. Det rättvisa resultatet är spin mot semaforer på samma transport: 2,2x.

**Hastighetsfördel över alla 24 körningar** (semaforvägen, mätt som förut):

| Storlek | Median (spann) | Körning 18–24 |
|---|---|---|
| 800 KB | **1,5x** (0,8–2,0) | 1,5 · 2,0 · 1,5 · 1,5 · 1,4 · 1,5 · 1,5 |
| 10 MB | **12,6x** (8,3–15,1) | 14,8 · 12,1 · 14,7 · 12,2 · 14,7 · 14,6 · 13,2 |
| 100 MB | **12,4x** (8,9–16,1) | 12,5 · 10,0 · 16,1 · 15,7 · 15,3 · 15,8 · 15,4 |
| 500 MB | **13,0x** (7,7–18,9) | 16,7 · 9,3 · 13,1 · 13,0 · 10,6 · 13,2 · 12,6 |

Körning 1–17 finns i tabellerna ovan. Skrivandelen på semaforvägen över körning 11–24 (14 körningar): 45,8 %, 91,2 %, 98,8 % och 99,7 %.

## Insikter

1. **Vid små payloads (800 KB) dominerar handslags-overheaden, inte kopieringskostnaden.** Båda metoderna gör en tur-och-retur med jämförbar syscall-kostnad (futex för semaforer, socket-syscalls för TCP), så skillnaden är bara 1,5x och skrivningen är bara 46 % av zero-copy-varvet; resten är handslaget. Med spin-handslag försvinner den kostnaden: varvet halveras och skrivningen blir 99 % av det. I en störd körning (körning 10) var zero-copy där till och med långsammare än TCP, 0,8x.
2. **Från 10 MB och uppåt dominerar kopieringen, och fördelen planar ut.** TCP kopierar datan två gånger genom kärnan, zero-copy skriver den en gång (ren minnesskrivning). Båda kostnaderna växer linjärt med datastorleken, så kvoten mellan dem blir ungefär konstant: omkring 12–13x (median över 24 körningar: 12,6x, 12,4x och 13,0x vid 10, 100 och 500 MB).
3. **Zero-copy-mekanismen i sig är nära optimal**: skrivningen är 99–100 % av varvet från 100 MB och 91 % vid 10 MB (median över sju körningar, mätt i samma varv). Resten var semaforernas syscall-overhead, inte en arkitektonisk begränsning, och spin-handslaget tar bort den: skrivningen blir 99–100 % av varvet vid alla storlekar. I user-space finns därmed inget kvar att vinna inom den här designen utan att betala med CPU; nästa steg är hårdvarunära synkronisering, i linje med nästa fas av projektet.
4. **TCP:s genomströmning planar ut (~2 200–2 300 MB/s) och blir t.o.m. mer instabil vid 500 MB** (p99 mer än dubbelt så hög som snittet) — ett tecken på buffertbegränsningar och schemaläggningsjitter i nätverksstacken som inte finns i den mycket enklare zero-copy-vägen.

## Kända begränsningar i denna mätning

- **Virtualiserad miljö** (Docker Desktop-VM på Apple Silicon), inte bare-metal målhårdvara — absoluta tal är interna referenspunkter, inte hårdvaruspecifikationer.
- **Stora variationer mellan körtillfällen** — hastighetsfördelen vid 500 MB varierade mellan 7,7x och 18,9x över 24 körningar på samma maskin med oförändrad kod. Enskilda tal från en enskild körning säger därför lite; använd medianerna och ange spannet.
- **p99 vid 500 MB är brusig** (bara 50 mätta varv ger ett osäkert percentil-estimat) — bekräftat tillräckligt för att visa trenden, men bör inte citeras som en exakt tail-latenssiffra.
- **Loopback-TCP, inte ett verkligt nätverk** — en riktig nätverkslänk (Ethernet/5G) hade adderat ytterligare latens ovanpå kopieringskostnaden, vilket bara hade förstärkt zero-copy-fördelen.
- **Enkeltrådad, en Producer/Consumer-relation** — inget testat kring samtidiga läsare/skrivare eller flera agenter, vilket blir relevant för en verklig multi-agent-fabric.

## Nästa steg

Denna mjukvaru-PoC visar att zero-copy-arkitekturen är sund och redan nära sitt eget prestandatak i user-space. Nästa fas (se [kontextdokument.md](../kontextdokument.md), begränsning: inget kernel-/hypervisor-/hårdvarusimulator-arbete förrän user-space-testerna är avklarade — vilket de nu är) är att flytta mekanismen till kisel-/firmwarenivå (Arm CCA, Confidential Shared Memory), vilket kräver hårdvaruexpertis utöver vad som går att generera från öppen träningsdata idag.

## Rådata och körbara artefakter

- Full benchmark-svit: [steg3-benchmarking/](../steg3-benchmarking/) (`cargo run --release --bin benchmark`)
- SOL-referens: [steg3-benchmarking/src/bin/sol_reference.rs](../steg3-benchmarking/src/bin/sol_reference.rs) (`cargo run --release --bin sol_reference`)
- Rådata per mätkörning: [matningar/](../matningar/), en fil per körning med commit och miljö. `scripts/reproduce.sh` sparar dit automatiskt. Körning 8 och 9 (2026-09-30) finns där; körning 1–7 och den enskilda körningen 2026-09-16 sparades bara som sammanfattningarna ovan.
