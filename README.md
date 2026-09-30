# Aegis Agentic Fabric — Proof of Concept

Zero-copy IPC via delat minne för AI-agent-kommunikation, benchmarkat mot en traditionell TCP-baserad nätverksstack. Full bakgrund och avgränsningar finns i [kontextdokument.md](kontextdokument.md).

**Status:** Steg 1–3 slutförda och verifierade på Linux (aarch64, container). Nästa fas (kisel-/firmwarenivå) är inte påbörjad — se [docs/speed-of-light-analysis.md](docs/speed-of-light-analysis.md#nästa-steg).

## Struktur

| Mapp | Innehåll |
|---|---|
| [steg1-zero-copy-ipc/](steg1-zero-copy-ipc/) | Process A/B över POSIX-delat minne (`shm_open`/`mmap`), synkroniserat med en namngiven semafor |
| [steg2-tcp-baseline/](steg2-tcp-baseline/) | Samma logik över TCP (loopback), rå binär serialisering, `TCP_NODELAY` |
| [steg3-benchmarking/](steg3-benchmarking/) | Automatiserad benchmark-svit: Zero-Copy vs TCP över 4 payload-storlekar (800 KB–500 MB), plus en Speed-of-Light-referens |
| [docs/speed-of-light-analysis.md](docs/speed-of-light-analysis.md) | Fullständig metodik, rådata, SOL-analys och kända begränsningar |
| [docs/robustness-findings.md](docs/robustness-findings.md) | Stresstestning: krascher, race conditions, felaktig indata — fynd, åtgärder och verifiering |
| [scripts/reproduce.sh](scripts/reproduce.sh) | Bygger, lintar, testar och mäter allt i en låst container med ett kommando |
| [.github/workflows/ci.yml](.github/workflows/ci.yml) | CI: bygg, clippy och alla tester på Linux vid varje push (mätsviten körs medvetet inte där) |

## Resultat i korthet

Median med spann inom parentes. Hastighetsfördelen gäller tio körningar. Andelen av skrivbandbredden gäller de sju första, eftersom den inte sparades per körning i den serien:

| Storlek | Zero-Copy snabbare än TCP | Andel av uppmätt skrivbandbredd |
|---|---|---|
| 800 KB | 1,5× (0,8–1,8) | 42 % (39–67) |
| 10 MB | 11,0× (8,3–12,6) | 92 % (88–100) |
| 100 MB | 11,6× (9,7–13,5) | 99 % (85–124) |
| 500 MB | 11,8× (7,8–18,9) | 102 % (68–160) |

Vid 800 KB dominerar handslagets overhead, inte kopieringen; i en störd körning var zero-copy där till och med långsammare än TCP (0,8×). Från 10 MB och uppåt kostar zero-copy ungefär vad det kostar att skriva datan en gång — den ligger vid sitt eget tak, och där finns inget kvar att vinna i user-space.

**Läs spannen, inte medianerna ensamma.** Samma kod på samma maskin gav mellan 7,8× och 18,9× vid 500 MB. Att enskilda körningar hamnar över 100 % av taket visar att referensmätningen inte är exakt nog att citeras som procentsats — slutsatsen är kvalitativ. Full metodik, rådata per körning och begränsningar finns i [docs/speed-of-light-analysis.md](docs/speed-of-light-analysis.md).

## Robusthet

Stresstestat i fem omgångar 2026-09-16–18 (se [docs/robustness-findings.md](docs/robustness-findings.md) för fullständig reproduktion och verifiering av varje punkt):

- **Timeout på alla väntningar** — semaforer (`sem_timedwait`, 10 s), TCP-överföring (`set_read_timeout`/`set_write_timeout`, 10 s) och anslutning (`accept_with_timeout`: 60 s i det handkörda steg 2, 10 s i steg 3). Täcker både en motpart som *dör*, en som *fryser* och en som aldrig startar; de två senare fick tidigare TCP-vägen att blockera för evigt utan felmeddelande.
- **`flock`-baserat ägarskap** av det delade minnet — en andra Producer-instans som råkar startas medan en första fortfarande kör vägras nu med ett tydligt fel, istället för att tyst ta över namnrymden.
- **Storlekskontroll (`fstat`) innan `mmap`** i steg 3 — felmatchad `array_len` mellan Producer och Consumer ger ett rent fel istället för ett `Bus error`.
- **`posix_fallocate` istället för `ftruncate`** — utrymmesbrist i `/dev/shm` (t.ex. standardcontainerns 64 MB) upptäcks vid uppsättningen som `ENOSPC`, istället för som ett `Bus error` mitt i första skrivningen.
- **Validerade argument** (`checked_mul`) — ett `array_len` vars bytestorlek spiller över `usize` gav tidigare tyst wrappad allokering och fabricerade mätresultat.
- **Valideringsfel fäller körningen hela vägen** — Consumer avslutar med felkod om datan inte kom fram korrekt (i alla tre steg), och orkestratorn inspekterar barnens exit-status i stället för att bara vänta in dem. Tidigare kunde en körning som larmade om trasig data ändå skriva ut en komplett tabell med exit 0.
- **21 automatiska tester** — enhetstester för statistiken och anslutningstimeouten, integrationstester som kör de riktiga binärerna som separata processer, och tester av orkestratorn mot avsiktligt felande barnprocesser. De som vaktar en tidigare bugg är verifierade som äkta skydd: de faller när motsvarande fix backas.
- **Rent under valgrind och AddressSanitizer** — noll fel, noll läckor och inga kvarglömda filbeskrivare i alla sex binärer. ASan verifierades med en positiv kontroll, så det rena resultatet betyder att verktyget tittade, inte att det var avstängt.
- **Synkroniseringen provocerad** — ~1,5 miljarder elementjämförelser (varje element, varje varv, i en fullvaliderande testkopia) med båda processerna låsta till samma kärna så att Producer avbryts mitt i skrivningen. Inte en enda avvikelse.

## Bygga och köra

Varje `stegN`-mapp är ett eget Cargo-paket. Kör på Linux (eller i en container på macOS/Windows):

```bash
./scripts/reproduce.sh        # bygger, kör alla tester och hela mätsviten i en låst container
```

Eller manuellt, om du vill gräva i enskilda binärer:

```bash
docker run -it --ipc=host -v "$(pwd)":/workspace -w /workspace rust:1.98.1 bash
cd steg1-zero-copy-ipc && cargo build --release   # eller steg2-tcp-baseline / steg3-benchmarking
cargo test --release                              # testerna startar riktiga processer, så de kräver Linux
```

Versionen är låst i [rust-toolchain.toml](rust-toolchain.toml) och i containertaggen, eftersom mätprotokollet i [docs/](docs/) gäller just rustc 1.98.1.

Se respektive mapps källkodskommentarer för körinstruktioner per binär (`producer`/`consumer` i steg 1–2, `benchmark`/`sol_reference` i steg 3).

### `--ipc=host`: verifierat

Flaggan behövs **bara** när Producer och Consumer körs i **separata** containrar (inte när båda körs i samma container, som i exemplet ovan — då delar de redan containerns eget IPC-namespace). Verifierat 2026-09-16:

- **Med `--ipc=host` på båda containrarna:** Consumer i container B läser korrekt data skriven av Producer i container A.
- **Utan flaggan:** Consumer i en separat container hittar inte alls det delade minnesobjektet (`shm_open` → `ENOENT`, "No such file or directory") — containrarna har helt isolerade IPC-namespaces som standard.

## Strategimaterial

- [Whitepaper (Claude Docs)](https://claude.ai/code/artifact/3a7e7802-43e2-438f-b407-6ef496791c6c)
- [Presentation (Slides)](https://claude.ai/artifact/EZXQ5Uk1C9d6f8WUsX6hKB)

Båda är privata artefakter — dela via sidans delningsmeny om någon annan ska kunna öppna dem.

## Licens

Proprietärt, med ensamrätt — se [LICENSE](LICENSE). Repot delas för utvärdering, inte för användning eller vidaredistribution.
