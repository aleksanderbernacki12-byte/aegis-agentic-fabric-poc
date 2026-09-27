# Aegis Agentic Fabric – PoC

Det här repot är **enbart Aegis-projektet**: zero-copy IPC, TCP-baseline och benchmarking (`steg1`–`steg3`), med dokumentation. Projektregler och avgränsningar står i [kontextdokument.md](kontextdokument.md).

## Arbeta bara här

- Ändra bara filer i det här repot. Andra projekt har egna repon och egna sessioner.
- Corrected Result Impact Triage är ett **separat projekt** i ett eget repo. Om en mapp `corrected-result-impact-triage/` finns här är den en kvarleva som håller på att flyttas ut. Ändra den aldrig från en Aegis-session.
- Kör `git status` och `git log --oneline -5` innan du ändrar något. Om det finns commits eller osparade ändringar du inte känner igen kommer de från en annan session: stanna och fråga användaren.
- En session per repo. Repo guard-kroken (`~/.claude/hooks/repo_guard.py`) nekar skrivningar om en annan levande session redan arbetar här. Kringgå den inte; säg till användaren.
