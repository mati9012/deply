# Zasady projektu Deply

Deply to samodzielnie hostowana platforma wdrożeń na własny VPS. Wersja angielska zasad dla współautorów: `CONTRIBUTING.md`. Obie wersje zmieniamy razem.

## Decyzje

- Decyzje produktowe, architektoniczne i dotyczące bezpieczeństwa podejmuje właściciel projektu. Gdy opis zostawia wybór albo sobie przeczy, pytamy przed pisaniem kodu.
- Podjęte decyzje są w `docs/architecture.pl.md`. Nie zmieniamy ich po cichu.
- Robimy tylko uzgodniony zakres. Pomysły spoza zakresu zgłaszamy, nie dopisujemy.

## Czysty kod

- Kod tłumaczy się sam: precyzyjne nazwy, małe funkcje, stałe zamiast magicznych liczb.
- Bez martwego kodu i bez duplikacji.
- Dane z zewnątrz zamieniamy na typy z `crates/core/src/values.rs` już na granicy. Dalej nie krążą surowe napisy.
- `unsafe`, `unwrap`, `expect` i `panic!` są zablokowane przez linter.

## Bez komentarzy

- Nie piszemy komentarzy w żadnym pliku. Gdy coś wymaga wyjaśnienia, poprawiamy nazwę albo opisujemy to w `docs/`.
- Wyjątki: shebang, dyrektywy narzędzi i numer wersji przy akcji GitHub przypiętej do SHA (czyta go Dependabot).

## Bezpieczeństwo

- Każda zmiana zaczyna się od pytania, co zrobi z nią atakujący: anonimowy klient API, złośliwy Dockerfile, przejęta aplikacja.
- Nigdy nie uruchamiamy poleceń powłoki złożonych z danych użytkownika.
- Kontenery użytkownika nie dostają same z siebie socketu Dockera, ścieżek hosta ani trybu privileged. Dostają je tylko usługi, których plik Compose o to prosi, bo właściciel panelu jest właścicielem serwera, i tylko w aplikacjach, które on kontroluje, nigdy z innego konta. Dostępu do API Caddy nie dostaje żadna.
- Sekrety nie trafiają do repo, logów, odpowiedzi API ani obrazów. Tokeny i kody zapisujemy wyłącznie jako skróty.
- Nowe trasy API dodajemy do chronionego routera. Trasa publiczna wymaga zgody właściciela.
- Obrazy przypinamy do digestów, a akcje GitHub do SHA.
- Nowa zależność musi być uzasadniona i przejść `cargo deny`.

## Testy

- Każda zmiana zachowania ma test e2e na prawdziwym Dockerze, PostgreSQL, BuildKit i Caddy. Zabezpieczenie bez testu, który próbuje je obejść, jest niedokończone.
- Przed oddaniem pracy muszą przejść:
  - `cargo fmt --all --check`
  - `cargo clippy --workspace --all-targets`
  - `cargo test --workspace --lib --bins`
  - `npm --prefix apps/web run lint`
  - `npm --prefix apps/web run build`
  - `cargo test --package deply --test e2e -- --test-threads=4`
- Testów nie wyłączamy i nie osłabiamy, żeby przeszły.

## Git

- `main` jest chroniony. Każda zmiana idzie przez PR z zielonym CI.
- Commit i push tylko na wyraźną prośbę właściciela.
- Autor commitów: `89378942+mati9012@users.noreply.github.com`. Prywatny e-mail nie trafia do repo.
- Nazwy, API, komunikaty i commity są po angielsku. README, SECURITY i architektura mają wersję angielską i polską, zmieniane razem.
