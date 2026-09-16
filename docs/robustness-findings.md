# Robusthetstestning: fynd och åtgärder

**Datum:** 2026-09-16
**Syfte:** Stresstesta arkitekturen i utvecklingssyfte (krascher, race conditions, felaktig indata) och åtgärda det som hittades.

Alla fynd nedan reproducerades empiriskt i en Linux-container innan de åtgärdades, och alla åtgärder verifierades genom att köra om exakt samma scenario efteråt.

## 1. Kritiskt: zero-copy-vägen hängde för evigt om motparten dog

**Reproduktion:** startade `shm_producer` (100 MB payload, 2000 varv) och `shm_consumer`, dödade Consumer hårt (`SIGKILL`) ~20 ms in. Producer satt kvar i `sem_wait` i minst 29 sekunder utan framsteg, inget felmeddelande, ingen timeout.

Jämförelse: samma scenario över TCP gav omedelbart `Error: Os { code: 104, kind: ConnectionReset, message: "Connection reset by peer" }` och processen avslutade rent - kärnan vet när en TCP-motpart dör, en POSIX-semafor har ingen sådan mekanism.

**Åtgärd:** `sem_wait_with_timeout()` (`steg1-zero-copy-ipc/src/lib.rs`, `steg3-benchmarking/src/lib.rs`) ersätter alla `sem_wait`-anrop med `sem_timedwait` mot en absolut deadline (`SEM_TIMEOUT_SECS = 10`). Vid timeout: tydligt felmeddelande, resurserna städas, processen avslutar med felkod istället för att hänga.

**Verifierat:** samma döda-Consumer-scenario efter fixen → Producer gav upp efter exakt 10s med `Timeout efter 10s: Consumer svarade inte - kraschad eller för långsam?`, `/dev/shm` städat.

Orkestratorn (`benchmark.rs`) uppdaterades samtidigt: om ett barn avslutar tidigt (EOF på stdout istället för väntade latensrader) ger den nu ett tydligt fel med varv-antal och exit-status, istället för att panika på ett tomt/otolkbart värde.

## 2. Högt: två samtidiga Producer-instanser kunde tyst förstöra varandras session

**Reproduktion:** startade Producer A (interaktiv, höll resurserna öppna), startade sedan Producer B medan A fortfarande levde. B startade helt utan fel - unlink:ade tyst A:s delade minne/semaforer och skapade nya under samma namn. När B avslutade och städade (som designat) togs namnen bort helt. Resultat: A:s process levde fortfarande, men en ny Consumer fick `Har Producer startats först?` trots att en producer faktiskt kördes.

**Rotorsak:** den ursprungliga "städa bort kvarlämningar från en krasch"-logiken (unlink-innan-create) skyddade mot krascher men hade ingen mekanism för att skilja en genuin krasch från en redan körande instans.

**Åtgärd:** ett exklusivt, icke-blockerande `flock()` på själva shm-filbeskrivaren (`producer.rs` i steg 1, `shm_producer.rs` i steg 3), hållet öppet under hela processens livstid. En andra instans som inte kan ta låset (`EWOULDBLOCK`) avslutar direkt med ett tydligt fel istället för att ta över. Kärnan släpper låset automatiskt om innehavaren dör - oavsett orsak, inklusive SIGKILL - så självläkning efter en krasch kräver ingen separat unlink-logik längre.

**Verifierat:** samma två-instanser-scenario efter fixen → Producer B avslutade direkt med `En annan Producer-instans kör redan (kunde inte låsa delat minne). Avbryter.` (exit-kod 1), och Producer A slutförde sin körning helt ostört.

## 3. Medel: felmatchad array-längd gav ett kryptiskt SIGBUS

**Reproduktion:** körde `shm_consumer` med en 5× större `array_len` än vad `shm_producer` faktiskt allokerat. Resultat: `Bus error`, processen kraschade på OS-nivå utan att Rust-felhanteringen fångade något.

**Åtgärd:** `shm_consumer.rs` gör nu `fstat` på shm-filbeskrivaren och jämför den faktiska storleken mot vad den efterfrågade `array_len` kräver, innan `mmap` anropas. Vid missmatch: tydligt fel med båda storlekarna, ingen mmap, ingen krasch.

**Verifierat:** samma missmatch-scenario efter fixen → `Storleksmissmatch: Producer allokerade 8000000 bytes, denna Consumer förväntar sig 40000000 bytes (array_len=5000000)`, exit-kod 1, inget SIGBUS.

## 4. Lågt: SIGKILL av Producer läckte `/dev/shm`-objekt (löst som bieffekt av fynd 2)

Redan känt och förväntat (ingen kod kan köras efter SIGKILL). Löst av flock-fixen: nästa Producer-instans kan alltid ta det frigjorda låset och återanvänder objektet via `ftruncate`, istället för att förlita sig på unlink-vid-start.

## Övrigt

`cargo clippy --all-targets` kördes på alla tre projekt och samtliga varningar åtgärdades: manuell storleksberäkning (`values.len() * size_of::<f64>()` → `size_of_val(values)`), indexbaserade loopar (`for j in 0..n { arr[j] = ... }` → `for (j, slot) in arr.iter_mut().enumerate()`), samt en `unsafe fn`-märkning som clippy krävde för den nya `sem_wait_with_timeout` (tar en rå pekare). Alla tre projekt bygger och kör clippy helt utan varningar.

## Vad som INTE åtgärdades

- **p99-brus vid 500 MB** (få mätta varv ger ett osäkert percentilestimat) - bekräftat i [speed-of-light-analysis.md](speed-of-light-analysis.md), medvetet oförändrat på uttrycklig begäran.
- **Ingen låsning i steg 2 (TCP)** - onödigt: TCP upptäcker redan en död motpart via kärnan (se fynd 1).
- **Ingen skydd mot att två helt separata `benchmark`-körningar delar samma hårdkodade shm/TCP-namn/port samtidigt** - flock-fixen förhindrar att de korrumperar varandra (den ena vägras start), men de kan fortfarande inte köra parallellt mot varandra. Inte ett problem för avsett bruk (en benchmark-körning i taget), men värt att känna till.
