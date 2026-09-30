#!/usr/bin/env bash
#
# Reproducerar hela PoC:n i en låst container: bygger, lintar, kör alla
# tester och mäter. SOL-taket mäts omedelbart intill benchmarken - mäts de
# vid olika tillfällen går kvoten inte att jämföra (se fynd 18 i
# docs/robustness-findings.md).
#
# Användning:
#   ./scripts/reproduce.sh                 # allt, inklusive mätsviten (~10 min)
#   ./scripts/reproduce.sh --utan-matning  # bara bygg, lint och tester
#
# Varje mätkörning sparas i matningar/<UTC-tid>.txt, med commit, miljö och
# värdens last före och efter (störda körningar ska gå att förklara).
# Medianer över flera körningar ska kunna räknas om ur rådata; tidigare
# sparades bara sammanfattningar och gick inte att komplettera.
#
# Obs: containern kör som root, så target/ kan bli root-ägd på Linux-värdar.
# Kör med --user "$(id -u):$(id -g)" och CARGO_HOME i en skrivbar katalog om
# det är ett problem.

set -euo pipefail

IMAGE="rust:1.98.1"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PAKET=(steg1-zero-copy-ipc steg2-tcp-baseline steg3-benchmarking)

MED_MATNING=1
if [[ "${1:-}" == "--utan-matning" ]]; then
    MED_MATNING=0
elif [[ -n "${1:-}" ]]; then
    echo "Okänt argument: $1" >&2
    exit 2
fi

command -v docker >/dev/null 2>&1 || {
    echo "docker hittades inte. Installera Docker och försök igen." >&2
    exit 1
}
docker info >/dev/null 2>&1 || {
    echo "Docker-daemonen svarar inte. Starta Docker Desktop och försök igen." >&2
    exit 1
}

TIDPUNKT="$(date -u +%Y-%m-%dT%H%M%SZ)"
MATFIL="matningar/$TIDPUNKT.txt"
COMMIT="$(git -C "$ROOT" describe --always --dirty)"
VARDLAST_FORE="$(uptime)"

# --ipc=host ger containern värdens /dev/shm. Utan den är den bara 64 MB,
# vilket inte räcker till 500 MB-payloaden (Producer felar då med ENOSPC).
docker run --rm --ipc=host \
    -v "$ROOT":/workspace -w /workspace \
    -e PAKET="${PAKET[*]}" -e MED_MATNING="$MED_MATNING" \
    -e TIDPUNKT="$TIDPUNKT" -e MATFIL="$MATFIL" -e COMMIT="$COMMIT" \
    -e VARDLAST_FORE="$VARDLAST_FORE" \
    "$IMAGE" bash -euo pipefail -c '
echo "=== Miljö ==="
rustc --version
echo "vCPU: $(nproc)"
echo "/dev/shm: $(df -h /dev/shm | tail -1 | awk "{print \$2}")"
echo

for p in $PAKET; do
    echo "=== $p ==="
    cd "/workspace/$p"
    cargo build --release
    cargo clippy --release --all-targets -- -D warnings
    cargo test --release
    echo
done

if [[ "$MED_MATNING" == "1" ]]; then
    mkdir -p /workspace/matningar
    cd /workspace/steg3-benchmarking
    {
        echo "Start (UTC): $TIDPUNKT"
        echo "Commit: $COMMIT"
        rustc --version
        echo "vCPU: $(nproc)"
        echo "Värdlast innan containern startade (värdens uptime, 1/5/15 min): $VARDLAST_FORE"
        echo
        echo "=== Tak: ren skrivbandbredd (mäts direkt före benchmarken) ==="
        ./target/release/sol_reference
        echo
        echo "=== Mätsvit: Zero-Copy mot TCP ==="
        ./target/release/benchmark
    } 2>&1 | tee "/workspace/$MATFIL"
    # Containern kör som root; värden behöver kunna lägga till lasten efter.
    chmod a+w "/workspace/$MATFIL"
fi
'

if [[ "$MED_MATNING" == "1" ]]; then
    {
        echo
        echo "Värdlast efter (inkluderar mätningens egen last): $(uptime)"
    } | tee -a "$ROOT/$MATFIL"
    echo
    echo "Mätningen sparad i $MATFIL"
fi
