# Robusthetstestning: fynd och åtgärder

**Datum:** 2026-09-16 (omgång 1–2), 2026-09-17 (omgång 3–4), 2026-09-18 (omgång 5)
**Syfte:** Stresstesta arkitekturen i utvecklingssyfte (krascher, race conditions, felaktig indata) och åtgärda det som hittades.

Alla fynd nedan reproducerades empiriskt i en Linux-container innan de åtgärdades, och alla åtgärder verifierades genom att köra om exakt samma scenario efteråt.

Dokumentet innehåller tre testomgångar: **omgång 1** (krascher, race conditions, felaktiga argument), **omgång 2** (stillastående motpart, heltalsspill, resursgränser, samt granskning av omgång 1:s egna fixar) **omgång 3** (granskning av omgång 2:s fixar, som visade sig vara halvt kopplade — plus en testsvit som gör att nästa lucka inte behöver hittas för hand) **omgång 4** (verktygsbaserad granskning: valgrind, AddressSanitizer och synkroniseringsstress — inga fynd) och **omgång 5** (stängning av restposter som tidigare lämnats medvetet oåtgärdade).

# Omgång 1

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

# Omgång 2

Andra testomgången riktades mot klasser som omgång 1 inte täckte: en motpart som *står stilla* i stället för att dö, heltalsspill i storleksberäkningar, resursgränser i miljön, samt en granskning av omgång 1:s egna fixar.

## 5. Kritiskt: TCP-vägen hängde för evigt om motparten FRÖS (inte dog)

Omgång 1 drog slutsatsen att "TCP misslyckas snyggt medan delat minne hänger". **Den slutsatsen var ofullständig**, och eftersom bara shm-vägen fick timeout blev TCP-vägen kvar med en obegränsad hängning.

**Reproduktion:** startade `tcp_producer`/`tcp_consumer` (100 MB payload) och frös Consumer med `SIGSTOP` i stället för att döda den. Producer blockerade i `write_all` när socket-buffertarna fyllts: **noll CPU-ticks på 6 sekunder** (`utime+stime` oförändrad), processtatus `S`, `wchan = wait_woken`. Efter `SIGCONT` på Consumer återupptogs arbetet direkt (651 → 786 ticks på 4 s), vilket bekräftar att det var ren flödeskontroll och inte en krasch.

**Rotorsak:** TCP upptäcker en *död* motpart (kärnan skickar RST), men har ingen tidsgräns för en motpart som bara slutar läsa — swap-storm, schemaläggningssvält, en pausad process eller en deadlock i motparten räcker.

**Åtgärd:** `set_read_timeout`/`set_write_timeout` (`IO_TIMEOUT_SECS = 10`) på alla TCP-strömmar i steg 2 och steg 3.

**Verifierat:** samma frysningsscenario efter fixen → Producer avslutade efter ~10 s med `Error: Os { code: 11, kind: WouldBlock }` i stället för att hänga.

## 6. Allvarligt: heltalsspill gav "lyckade" körningar med fabricerade siffror

**Reproduktion:** `shm_producer 2305843009213693953 3` (2^61+1). `array_len * 8` spiller över `usize` och wrappar tyst till **8 bytes** — bekräftat med `ls -l /dev/shm` (objektet blev 8 bytes). Ingen krasch: slice-iteratorns slutpekare wrappar på samma sätt, så skrivloopen skrev ett enda element och gick vidare.

Med en matchande Consumer rapporterade verktyget **framgång**: Producer skrev latenser (5 500 ns för vad den trodde var 2,3 exabyte, dvs. en genomströmning på ~10^18 MB/s), och Consumer avslutade med **exit-kod 0**. För ett mätverktyg är det värre än en krasch — siffrorna ser giltiga ut.

**Åtgärd:** `parse_args()` avvisar nu `array_len == 0`, `iterations == 0` och varje `array_len` vars bytestorlek inte ryms i `usize` (`checked_mul`), med ett tydligt felmeddelande.

**Verifierat:** alla tre fallen ger nu `[fel] array_len måste vara > 0 och array_len * 8 får inte spilla över usize (fick …)` respektive `[fel] iterations måste vara > 0`, exit-kod 1.

## 7. Allvarligt: valideringsfel påverkade inte exit-koden

Upptäckt som bieffekt av fynd 6: Consumer skrev `VARNING: 4 av 4 varv hade valideringsfel` men avslutade ändå med **exit-kod 0**, så orkestratorn hade accepterat och rapporterat siffror från en överföring där datan bevisligen inte kom fram.

**Åtgärd:** både `shm_consumer` och `tcp_consumer` returnerar nu `InvalidData` vid minst ett valideringsfel, vilket ger exit-kod 1 och får orkestratorn att avbryta.

**Verifiering:** ändringen är en tidig `return Err(...)` i stället för enbart en utskrift, och är verifierad genom kodgranskning plus kompilering — inte genom en egen reproduktion, eftersom det inte går att framkalla äkta dataförvanskning mitt i en överföring på beställning nu när spill-vägen (fynd 6) är stängd.

## 8. Miljöfälla: SIGBUS mot en liten `/dev/shm`

**Reproduktion:** körde 100 MB-payloaden i en **standardcontainer utan `--ipc=host`**, där `/dev/shm` bara är 64 MB. `ftruncate` lyckades (tmpfs tillåter att storleken deklareras), `mmap` lyckades, och processen dog med `Bus error` vid första skrivningen bortom kapaciteten — efter att redan ha skrivit `READY`.

Vår egen dokumentation råkar undvika det genom att rekommendera `--ipc=host` (som ger VM:ens större `/dev/shm`), men vem som helst som kör en vanlig container eller CI-jobb träffar det utan användbar diagnostik.

**Åtgärd:** `posix_fallocate` i stället för `ftruncate` i båda Producer-binärerna. Den allokerar blocken direkt och felar med `ENOSPC` vid uppsättningen, i stället för att skjuta upp felet till en SIGBUS vid skrivningen.

**Verifierat:** samma 64 MB-container efter fixen → `[Producer] Inte plats för 100000000 bytes i /dev/shm. Öka den (docker: --shm-size=1g) eller kör med --ipc=host.` + `Error: Os { code: 28, kind: StorageFull }`. Inget SIGBUS.

## 9. Negativt resultat: timeout-fixen från omgång 1 är signalrobust

`sem_timedwait` kan enligt POSIX returnera `EINTR`, och fixen från omgång 1 behandlar allt utom `ETIMEDOUT` som ett hårt fel — vilket skulle avbryta en benchmark på en spurios signal. Testade genom att skicka `SIGSTOP` + `SIGCONT` till en Producer som satt i `sem_timedwait`: **ingen `EINTR`**, väntan återupptogs korrekt och timeouten löpte ut som den skulle.

Kvarstående teoretisk risk: signaler med en installerad hanterare (t.ex. `SIGPROF` under en profilerare) kan fortfarande ge `EINTR`. Inte åtgärdat, eftersom binärerna inte installerar några egna hanterare och det inte gick att framkalla i praktiken.

# Omgång 3

Utgångspunkt: frågan "återstår något?". Svaret blev ja — två fel av exakt den sort omgång 2 skulle ha stängt. Båda hittades genom att läsa koden i stället för att lita på föregående omgångs sammanfattning.

## 10. Allvarligt: orkestratorn kastade bort barnprocessernas exit-kod

Detta är den saknade halvan av **fynd 7**. Consumer avslutar numera korrekt med felkod vid valideringsfel — men ingen läste den koden:

```rust
producer.wait()?;
consumer.wait()?;
```

`?` propagerar bara fel från själva `wait`-anropet. En nollskild exit-kod från barnet returneras som `Ok(ExitStatus)` och passerar tyst. På den normala vägen — alla varv rapporterade — skrevs tabellen därför ut som om mätningen vore giltig.

**Reproduktion:** en slaskkopia av steg 3 med en enda liten payload och en `shm_consumer` som kvitterar alla varv men avslutar med kod 1 efteråt (samma beteende som ett äkta valideringsfel ger).

Före fixen:

```
[test] Kör Zero-Copy (3 mätta varv + 1 warm-up)... [shm_consumer] SIMULERAT valideringsfel
klar.
test     Zero-Copy        40.763µs       43.541µs       196.3 MB/s       1.0x
         TCP              41.056µs       48.875µs       194.9 MB/s          -
benchmark exit-kod: 0
```

En komplett, trovärdig tabell från en körning som larmade om trasig data.

**Åtgärd:** `run_method` inspekterar nu `status.success()` för båda barnen och returnerar ett fel som nämner vilken binär som föll.

**Verifierat:** samma experiment efter fixen → `Error: ... "shm_consumer avslutade med exit status: 1 - mätvärdena kasseras."`, exit-kod 1, ingen tabell.

## 11. Allvarligt: samma exit-kodsfel kvar i steg 1 och steg 2

Fynd 7 åtgärdades bara i steg 3:s consumers. Demobinärerna i steg 1 och 2 skrev fortfarande `Validering MISSLYCKADES` till stderr och returnerade sedan `Ok(())`, dvs **exit-kod 0**. Ett skript som kör dem såg en lyckad körning på korrupt data.

**Åtgärd:** båda returnerar nu `InvalidData`. I steg 1 sätts en flagga före `sem_close`/`munmap` och felet returneras först efter frigivningen, så felvägen inte läcker mappningen.

**Verifierat:** nya tester (se fynd 12) som körts både med och utan fixen — de faller när fixen backas.

## 12. Grundorsaken: noll automatiska tester

Fynd 10 och 11 överlevde två stresstestrundor av samma skäl: det fanns inget test alls i projektet. Fynd 7:s egen verifieringsrad säger rakt ut att den byggde på kodgranskning plus kompilering, inte på en reproduktion — och det var precis där luckan rymdes.

**Åtgärd:** 13 tester, valda för att fånga just de fel som hittats för hand:

| Var | Vad |
|---|---|
| `steg1-zero-copy-ipc/tests/validering.rs` | Testet agerar Producer via delat minne och matar Consumer korrekt respektive trasig data — felkod krävs i det senare fallet |
| `steg2-tcp-baseline/tests/validering.rs` | Samma sak över TCP: testet binder porten och skickar rätt antal bytes med fel innehåll |
| `steg3-benchmarking/src/lib.rs` | 8 enhetstester för snitt, nearest-rank-p99, genomströmning i decimal-MB, bytevyns aliasering och payload-tabellen |
| `steg3-benchmarking/tests/cli.rs` | Ogiltiga argument (noll, spill, icke-numeriskt) ska avvisas med `[fel]` och **inte** panika; hel körning ska ge exit 0 och en latensrad per varv; felmatchad `array_len` ska fällas |

Två av dem är verifierade som äkta skydd, inte bara grön text: med fixen backad faller `steg1`- respektive `steg2`-testet, och de blir gröna igen när fixen återinförs.

## 13. Kosmetiskt: rå panik på icke-numeriska argument

`parse_args` gav en Rust-panik (`called Result::unwrap() on an Err value`) för `array_len=abc`, direkt intill de tydliga `[fel]`-meddelanden som omgång 2 införde för noll och spill. All ogiltig indata rapporteras nu likadant.

# Omgång 4: verktygsbaserad granskning

Omgång 1–3 hittade fel genom att köra programmen och läsa koden. Den här omgången byter angreppssätt och låter verktyg titta på minneshantering och synkronisering. **Resultat: inga nya fynd.** Det dokumenteras här så att nästa person inte gör om samma verifiering i tron att den är ogjord.

## 14. Negativt resultat: valgrind memcheck rent på alla sex binärer

Kört på debug-byggen (overflow-checkar på, användbara stackspår) med `--leak-check=full --show-leak-kinds=definite,indirect --track-fds=yes`, där Producer och Consumer kördes parvis under var sin valgrind-instans.

| Binär | Fel | Läckt | Öppna fd vid avslut |
|---|---|---|---|
| steg 1 `producer` / `consumer` | 0 / 0 | 0 / 0 bytes | 3 (std) / 3 (std) |
| steg 2 `producer` / `consumer` | 0 / 0 | 0 / 0 bytes | 3 (std) / 3 (std) |
| steg 3 `shm_producer` / `shm_consumer` | 0 / 0 | 0 / 0 bytes | 3 (std) / 3 (std) |
| steg 3 `tcp_producer` / `tcp_consumer` | 0 / 0 | 0 / 0 bytes | 3 (std) / 3 (std) |

**Omkört 2026-10-01** för steg 3 `shm_producer` / `shm_consumer`, efter skrivloopens tidsstämpel (commit `9e4bca8`) och spin-handslaget (commit `8fcdbe9`), i båda synklägena: samma flaggor, 50 varv, 0 / 0 fel, 0 / 0 bytes läckt, 3 / 3 fd vid avslut. Övriga par är oförändrade sedan granskningen.

Att fd-räknaren stannar på 3 (bara stdin/stdout/stderr) bekräftar att `cleanup` faktiskt körs: Producern håller medvetet shm-deskriptorn öppen hela sin livstid för `flock`-låset, och stänger den först i städningen.

## 15. Negativt resultat: AddressSanitizer rent på alla fyra par

Byggt med `RUSTFLAGS="-Zsanitizer=address"` på nightly, explicit `--target aarch64-unknown-linux-gnu` så att byggskript inte instrumenteras. Inga fynd i något par, med läckdetektering påslagen.

**Positiv kontroll först:** ett rent ASan-resultat är värdelöst om runtimen inte var länkad. En avsiktlig `heap-buffer-overflow` (läsning 64 bytes bortom en `Vec`) byggd på samma sätt gav `ERROR: AddressSanitizer: heap-buffer-overflow` och exit-kod 1 — verktyget var alltså bevisligen aktivt när det sa att koden var ren.

**Omkört 2026-10-01** för shm-paret i steg 3 (rustc 1.101.0-nightly), i både semafor- och spinläget: den positiva kontrollen gav åter `heap-buffer-overflow` och exit 1, och paret körde 50 varv utan en enda rad på stderr i båda lägena.

ASan täcker stack- och global-överskridningar som valgrind missar. Värt att veta om täckningen: varken ASan eller memcheck lägger skyddszoner runt ett `mmap`:at shm-område, så en överskridning *inom* den delade mappningen fångas inte av något av verktygen — den gränsen vaktas i stället av storlekskontrollen (`fstat`) från fynd 3 och av `array_len`-valideringen från fynd 6.

## 16. Negativt resultat: synkroniseringen håller under provocerad interleaving

ThreadSanitizer kördes **inte**, och det är ett medvetet val: TSan ser bara trådar inom en process. Vår samtidighet ligger mellan två processer via delat minne och POSIX-semaforer, och TSan kan inte instrumentera motparten — ett rent resultat hade varit innehållslöst.

Det som faktiskt prövar happens-before-garantin (`sem_post` → `sem_wait`) är att tvinga fram ogynnsam interleaving och sedan kontrollera att Consumer ser exakt det Producer skrev.

> **Rättelse 2026-09-18.** Den första versionen av det här avsnittet påstod att Consumer validerar *varje* element i varje varv, och räknade därför fram "~1,5 miljarder elementjämförelser". Det var fel: `shm_consumer` kontrollerar bara **första och sista** elementet ([shm_consumer.rs:88](../steg3-benchmarking/src/bin/shm_consumer.rs#L88)), så körningen omfattade i själva verket ~520 000 jämförelser. Sista elementet är det som skrivs sist och därför det känsligaste enskilda provet, men en trasig mitt hade inte synts. Upptäckt när consumerns kod lästes om i samband med fynd 18. Tabellen nedan är en ny körning som gör det som ursprungligen påstods.

Körningen gjordes i en slaskkopia där Consumer jämför **varje** element mot förväntat värde i varje varv. Produktionsbinären ändrades inte: fullvalidering inuti den tidtagna loopen skulle blåsa upp Zero-Copy-latensen och förvränga benchmarken.

**Positiv kontroll först:** en Consumer vars förväntan avviker på element 500 (ett mittenelement som först/sist-kontrollen aldrig ser) larmade på 4 av 4 varv. Fullvalideringen tittar alltså bevisligen på mitten.

| Uppsättning | Varv | Elementjämförelser | Valideringsfel |
|---|---|---|---|
| 8 KB, båda processerna låsta till kärna 0 | 50 000 | 50 001 000 | 0 |
| 1 MB, båda låsta till kärna 0 | 5 000 | 625 125 000 | 0 |
| 1 MB, låsta till olika kärnor | 5 000 | 625 125 000 | 0 |
| 8 KB, båda låsta till kärna 0 | 200 000 | 200 001 000 | 0 |

(Jämförelserna inkluderar warm-up-varvet.) Samma kärna är det hårdare fallet: Producern blir avbruten mitt i sin skrivning och Consumer schemaläggs in i luckan. Totalt ~1,5 miljarder elementjämförelser utan en enda avvikelse.

## Två falska spår från riggen (värda att känna igen)

Båda såg först ut som defekter i koden och var det inte:

1. **`Open file descriptor 63: <inherited from parent>`** i valgrinds fd-rapport kom från bashs egen process-substitution (`< <(sleep 25; echo)`), inte från Producern. Med en fifo i stället försvann den.
2. **`shm_open` → `ENOENT` i Consumer** berodde på att `producer < /tmp/fifo` blockerar i *skalet* tills någon öppnar fifon för skrivning — Producern hade alltså inte startat än. Åtgärdat i riggen genom att öppna skrivarsidan först.

## Vad omgång 4 inte kunde svara på

Mätningarna är gjorda i en virtualiserad miljö (LinuxKit-VM på aarch64). Körning på fysisk hårdvara skulle framför allt påverka de absoluta siffrorna och SOL-procenten i [speed-of-light-analysis.md](speed-of-light-analysis.md), inte korrektheten — men det kräver en Linux-maskin som inte finns tillgänglig härifrån.

# Omgång 5: restposter

Två saker stod tidigare under "Vad som INTE åtgärdades". Båda är nu stängda, var för sig (fynd 17 och 19). Fynd 18 dök upp på vägen.

## 17. `accept()` fick en tidsgräns — den sista obegränsade väntan

README:n lovade "Timeout på alla väntningar", men `TcpListener::accept()` kunde vänta för evigt om Consumer aldrig startade. Påståendet var alltså inte sant förrän nu.

**Åtgärd:** `accept_with_timeout` i steg 2:s och steg 3:s bibliotek. Std:s `TcpListener` saknar accept-timeout, så lyssnaren sätts icke-blockerande och pollas var 5:e ms mot en deadline. Den accepterade socketen sätts uttryckligen tillbaka till blockerande läge: på BSD/macOS ärver den annars lyssnarens `O_NONBLOCK`, och `write_all` skulle ge `WouldBlock` mitt i överföringen. `accept` sker en gång före mätloopen, så pollningen påverkar inga mätvärden.

Tidsgränsen skiljer sig mellan stegen, medvetet:

| | Tidsgräns | Varför |
|---|---|---|
| Steg 2 | 60 s | Körs för hand — Consumer startas i en andra terminal, och det ska hinnas med |
| Steg 3 | 10 s | Orkestratorn startar Consumer direkt efter `READY`; samma budget som övrig I/O |

**Verifierat:**
- Båda producers utan någon Consumer: exit 1 med `Timeout efter 10s: ingen Consumer anslöt` (steg 3, uppmätt väntetid 10,011 s) respektive `Timeout efter 60s` plus en ledtråd om att starta Consumer (steg 2).
- Två nya enhetstester per bibliotek, båda kontrollerade mot backad fix. **Utan tidsgräns** (ursprungsbuggen) faller `accept_ger_upp_efter_tidsgransen` efter 5 s med `accept_with_timeout hängde` — testet kör funktionen i en egen tråd just för att en regression ska ge ett *fel* och inte ett test som hänger. **Med en naiv icke-blockerande accept** som ger upp vid första `WouldBlock` faller `accept_tar_emot_en_sen_men_giltig_anslutning`.

## 18. Mätbrus: SOL-kvoten och de absoluta siffrorna varierar mellan körtillfällen

Upptäckt under regressionskörningen för fynd 17. Koden är orörd på shm-vägen, men siffrorna skilde sig kraftigt från tidigare dagar:

| 500 MB | 2026-09-16/17 | 2026-09-18 |
|---|---|---|
| Zero-Copy | ~28 900 MB/s | 50 258 MB/s |
| TCP | ~2 000 MB/s | 4 131 MB/s |
| Hastighetsfördel | 14,5× | 12,2× |
| SOL-referens (skrivbandbredd) | ~29 000 MB/s | 38 452 MB/s |

Samma VM-specifikation båda gångerna (8 vCPU, ~4 GB, kernel 6.12.76-linuxkit). Det som skilde var att Docker Desktop hade startats om. På Apple Silicon placerar macOS VM:ens vCPU-trådar på prestanda- eller effektivitetskärnor efter systemets läge, så samma VM kan få mycket olika minnesbandbredd vid olika tillfällen.

Att Zero-Copy den dagen mättes till **130 % av sitt eget tak** visade att jämförelsen dessutom var skev: benchmarken och SOL-referensen hade körts vid olika tillfällen. Körda direkt efter varandra, tre gånger:

| Omgång | SOL 500 MB | Zero-Copy 500 MB | Kvot |
|---|---|---|---|
| 1 | 36 441 MB/s | 33 719 MB/s | 93 % |
| 2 | 35 564 MB/s | 33 559 MB/s | 94 % |
| 3 | 35 341 MB/s | 40 079 MB/s | 113 % |

En tredje körning, 2026-09-20 via `scripts/reproduce.sh` (som mäter taket omedelbart före sviten), föll utanför båda de tidigare spannen:

| 500 MB | Värde |
|---|---|
| SOL-referens | 41 098 MB/s |
| Zero-Copy | 26 690 MB/s (**65 % av taket**) |
| Zero-Copy p99 | 164,6 ms (mot ~15 ms i en lugn körning) |
| TCP p99 | 1,04 s |
| Hastighetsfördel | 15,3× |

Den uppblåsta p99:an tyder på att värden var upptagen under körningen, vilket drar upp medelvärdet och därmed trycker ner kvoten. Det är en hypotes, inte något jag verifierat: jag mätte inte värdlasten samtidigt.

Tre slutsatser:

1. **SOL-kvoten vid 500 MB har uppmätts mellan 65 % och 113 %** i enskilda körningar, med de flesta värdena kring 85–95 % (jämför [speed-of-light-analysis.md](speed-of-light-analysis.md)). Att köra taket omedelbart intill mätningen är nödvändigt men inte tillräckligt: 50 varv räcker inte för ett stabilt medelvärde när värden är ojämnt belastad.
2. **Absoluta tal och hastighetsfördelen beror på körtillfället.** Hastighetsfördelen vid 10–500 MB har uppmätts till mellan 9× och 15×, och det skiljer inte bara mellan dagar: två fullständiga körningar samma dag, en timme isär och med oförändrad kod på mätvägen, gav 10,2–12,2× respektive 9,0–9,2× (den senare vid regressionen för fynd 19). Den kvalitativa slutsatsen står sig i alla körningar: TCP:s dubbla kopiering gör gapet ungefär en storleksordning från 10 MB och uppåt. Ett enskilt tal som "14,6×" gör det inte.
3. **En trovärdig siffra kräver upprepning.** ~~Innan materialet uppdateras bör sviten köras flera gånger~~ — **gjort 2026-09-20:** sju körningar i följd, med taket mätt omedelbart före varje benchmark. Medianer och spann finns i [speed-of-light-analysis.md](speed-of-light-analysis.md#upprepad-mätserie-7-körningar-2026-09-20), och både README och analysdokumentet anger numera spridning i stället för enskilda tal.

Serien bekräftade fyndet: hastighetsfördelen vid 500 MB varierade mellan 9,8x och 18,9x över sju körningar med oförändrad kod. Den visade också att medianerna ligger nära de ursprungliga siffrorna (14,1x mot 14,4x), och att zero-copy vid ≥10 MB ligger på 92–102 % av en ren skrivloop — alltså högre än de 85–90 % som tidigare dokumenterats från en enskild körning.

**Åtgärdat 2026-10-01** (commit `9e4bca8`). Producer tar tid på sin skrivloop inuti varje varv, och andelen räknas som median(skrivtid) / median(hela varvet) över samma varv. Taket och överföringen mäts då samtidigt. Över sju körningar låg andelen vid 500 MB på 99,5–99,7 %; den gamla metoden gav 62–138 % i samma körningar. Se [speed-of-light-analysis.md](speed-of-light-analysis.md#skrivandel-mätt-i-samma-varv-2026-10-01). Två nya tester vaktar att Zero-Copy-vägen rapporterar en skrivtid inom varje varv; båda faller när Producer backas till en kolumn.

## 19. Orkestratorns exit-kodskontroll fick ett automatiskt test

Fynd 10 var bara verifierat empiriskt, i en slaskkopia. `benchmark` tar inga argument och kör alltid alla fyra payload-storlekar, så `run_method` gick inte att driva från ett test.

**Åtgärd:** `run_method` flyttades från `benchmark.rs` till biblioteket och tar nu **sökvägar** i stället för binärnamn. `sibling_binary` stannar i orkestratorn, eftersom den hänger på `current_exe`. Ett test kan därmed ge den egna, avsiktligt felande "binärer" i form av små skalskript. Två beteenden ändrades på vägen, båda i den gren där Producer aldrig skriver `READY`: den gav tidigare en `panic!` och lämnade Producern kvar som föräldralös process. Nu returneras `InvalidData`, och Producern dödas och skördas först.

Fyra tester i `steg3-benchmarking/tests/orkestrering.rs`:

| Test | Scenario |
|---|---|
| `lyckad_korning_ger_en_latens_per_varv` | Riktiga TCP-binärer, 3 varv → 3 latenser |
| `consumer_som_faller_efter_sista_varvet_kasserar_matningen` | Den riktiga `shm_consumer` kvitterar alla varv, sedan exit 3 → fel som namnger binären. **Regressionsskydd för fynd 10.** |
| `producer_som_dor_mitt_i_matningen_ger_fel` | Producer skriver `READY` och dör → `UnexpectedEof` |
| `producer_utan_ready_ger_fel_och_lamnas_inte_kvar` | Producer skriver något annat och somnar → `InvalidData`, och processen finns inte kvar i `/proc` |

Skripten skrivs en gång via `OnceLock` innan något test startar en process. Annars kan en parallell `fork` ärva skrivdeskriptorn, och `exec` av skriptet fallerar då med `ETXTBSY` — en klassisk källa till flakiga tester.

**Verifierat mot backade fixar**, där varje regression fångades av exakt det test som ska fånga den och av inget annat:

| Regression | Fångas av | Utfall |
|---|---|---|
| A: exit-status läses inte (ursprungsbuggen i fynd 10) | `consumer_som_faller…` | `run_method` returnerade `[15.792µs, 14.042µs, 13.792µs]` trots att Consumer fallit |
| C: Producer utan READY lämnas kvar | `producer_utan_ready…` | `Producer (pid 1794) finns kvar` |
| D: Producer dödas men skördas aldrig (zombie) | `producer_utan_ready…` | `Producer (pid 1914) finns kvar` |

Test 4 skärptes innan verifieringen: den första versionen kontrollerade bara att `run_method` returnerade snabbt. Det fångar en funktion som väntar in Producern, men inte en som lämnar den kvar. Nu skriver skriptet sitt PID till en fil, och testet kräver att `/proc/<pid>` är borta, vilket betyder både dödad och skördad.

## Vad som INTE åtgärdades

- **p99-brus vid 500 MB** (få mätta varv ger ett osäkert percentilestimat) - bekräftat i [speed-of-light-analysis.md](speed-of-light-analysis.md), medvetet oförändrat på uttrycklig begäran.
- **Ingen låsning i steg 2 (TCP)** - portbindningen är i praktiken låset: en andra instans får `EADDRINUSE`.
- **Ingen skydd mot att två helt separata `benchmark`-körningar delar samma hårdkodade shm/TCP-namn/port samtidigt** - flock-fixen förhindrar att de korrumperar varandra (den ena vägras start), men de kan fortfarande inte köra parallellt mot varandra. Inte ett problem för avsett bruk (en benchmark-körning i taget), men värt att känna till.
