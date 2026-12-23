# Deply

**Wdrażaj aplikacje, nie infrastrukturę.**

[![CI](https://github.com/mati9012/deply/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/mati9012/deply/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/mati9012/deply)](https://github.com/mati9012/deply/releases/latest)
[![License](https://img.shields.io/github/license/mati9012/deply)](LICENSE)

[English version](README.md)

Deply to samodzielnie hostowana platforma wdrożeń na własny VPS. Wskazujesz repozytorium GitHub z plikiem Dockerfile albo Compose. Deply buduje obraz w izolacji, uruchamia kontener, czeka na health check i dopiero wtedy kieruje do niego ruch. Wszystko działa na Twoim serwerze: jeden plik programu, PostgreSQL i rootless Docker.

![Przegląd aplikacji i baz danych w panelu Deply](docs/images/overview.pl.png)

[Instalacja](#instalacja) · [Możliwości](#możliwości) · [Zanim użyjesz na produkcji](#zanim-użyjesz-na-produkcji) · [Architektura](docs/architecture.pl.md) · [Bezpieczeństwo](SECURITY.pl.md)

## Screeny

| | |
| --- | --- |
| ![Działająca wersja obsługuje gości, dopóki nowa nie przejdzie health checku](docs/images/deployment.pl.png)<br>Działająca wersja obsługuje gości, dopóki nowa nie przejdzie health checku | ![Adres, aktywna wersja i zużycie aplikacji](docs/images/application.pl.png)<br>Adres, aktywna wersja i zużycie aplikacji |
| ![Logi na żywo z ukrytymi sekretami](docs/images/logs.pl.png)<br>Logi na żywo z ukrytymi sekretami | ![Prywatna baza PostgreSQL i jej kopie](docs/images/database.pl.png)<br>Prywatna baza PostgreSQL i jej kopie |

Screeny pokazują prawdziwy panel z przykładowymi danymi. Odtworzysz je poleceniem `npm --prefix apps/web run screenshots`.

## Możliwości

**Wdrażanie**

- Publiczne i prywatne repozytoria GitHub, wybrane z listy albo wklejone jako link
- Dockerfile albo kilka usług z pliku Docker Compose, w razie potrzeby z własnymi adresami
- Nowe commity wdrażane w około minutę po pushu, włączane osobno dla każdej aplikacji
- Przełączanie bez przerwy: wersja, która nie przejdzie health checku, nigdy nie dostaje ruchu
- Przywracanie jednej z 3 poprzednich wersji bez builda i anulowanie wdrożenia
- Obrazy z prywatnych rejestrów

**Działanie**

- Jedna domena serwera daje każdej nowej aplikacji własny adres HTTPS, na przykład `app.example.com`
- Własne domeny ze sprawdzaniem DNS i automatycznymi certyfikatami, a dla serwera bez domeny adres testowy
- Zmienne środowiskowe, zaszyfrowane sekrety, których nie da się odczytać z powrotem, i wgrywanie pliku `.env`
- Logi na żywo z wyszukiwaniem i poziomami, CPU i pamięć z ostatniej godziny
- Bazy PostgreSQL w prywatnych sieciach, z codziennymi szyfrowanymi kopiami, przywracaniem i pobieraniem
- Kopie danych aplikacji Compose na żądanie
- Odtwarzanie aplikacji i przerwanych wdrożeń po restarcie oraz sprzątanie starych obrazów

**Bezpieczeństwo**

- Rootless Docker, buildy w jednorazowych kontenerach bez uprawnień, z limitem CPU, pamięci i czasu
- Panel domyślnie prywatny; publiczny może być tylko z logowaniem dwuskładnikowym
- Konta dla zaufanych osób, z wymaganym logowaniem dwuskładnikowym i własnym połączeniem z GitHubem
- Firewall, który odcina aplikacje od sieci prywatnych i metadanych chmury
- Audit log i wydania sprawdzane względem procesu, który je zbudował

Panel jest po polsku i angielsku i działa na telefonie.

## Instalacja

Potrzebujesz serwera z Ubuntu 22.04 lub nowszym, na którym nic jeszcze nie działa w Dockerze. Uruchom na nim:

```bash
curl -fsSL https://github.com/mati9012/deply/releases/latest/download/install.sh -o install.sh && sudo bash install.sh
```

Skrypt sprawdza, czy wydanie zbudowało to repozytorium na GitHubie, zakłada użytkownika `deply` bez uprawnień administratora, instaluje rootless Dockera, PostgreSQL i firewall, a potem uruchamia Deply. Na końcu wypisuje, jak otworzyć panel, i kod startowy. Panel jest dostępny tylko przez tunel SSH, dopóki nie upublicznisz go w panelu, co wymaga domeny serwera i logowania dwuskładnikowego. Jeśli aplikacje mają być publiczne, otwórz porty 80 i 443 w firewallu dostawcy.

Aby zaktualizować Deply, uruchom to samo polecenie. Ustawienia i dane zostają, a przed zmianą baza Deply zapisuje się do `/home/deply/.local/state/deply/before-update.sql`.

Te polecenia działają na serwerze jako użytkownik `deply`. Wstaw wybrane w miejsce `setup`:

```bash
sudo -iu deply bash -c 'set -a; . ~/deply/.env; ~/.local/bin/deply setup'
```

| Polecenie | Do czego służy |
| --- | --- |
| `setup` | Nowy kod startowy dla serwera bez właściciela |
| `reset-password` | Nowe hasło właściciela, gdy go nie pamięta |
| `reset-two-factor` | Wyłącza logowanie dwuskładnikowe właściciela po zgubieniu telefonu i ukrywa panel |

## Konta

Właściciel może wpuścić do panelu inne osoby na ekranie **Konta**. Wybierasz e-mail i pierwsze hasło i sam je przekazujesz. Zanim panel cokolwiek pokaże, ta osoba musi włączyć logowanie dwuskładnikowe.

| | Właściciel | Inne konta |
| --- | --- | --- |
| Aplikacje, sekrety, bazy, kopie, rejestry | Wszystko | Wszystko |
| GitHub | Własne połączenie | Własne połączenie, nigdy to właściciela |
| Pliki Compose, które proszą o dostęp do serwera | Tak | Nie |
| Konta, domena serwera, publiczny panel | Tak | Nie |

Po usunięciu konta osoba od razu traci dostęp, a jej aplikacje działają dalej. Gdy zgubi telefon albo hasło, usuń konto i załóż je ponownie.

## Zanim użyjesz na produkcji

Deply to młody projekt z jednym opiekunem, więc przygotuj się na dzień, w którym coś zawiedzie:

- **Trzymaj kopię danych poza serwerem.** Kopie zapasowe zostają na tym samym serwerze i Deply nigdzie ich nie wysyła. Pobierz potrzebne z panelu albo kopiuj sam te pliki:
  - `/home/deply/.local/state/deply/secret.key`, bez którego nie otworzysz sekretów ani kopii
  - `/home/deply/.local/state/deply/backups`
  - zrzut bazy Deply, na przykład ten sprzed aktualizacji
- **Włącz logowanie dwuskładnikowe** na swoim koncie, nawet jeśli panel zostaje prywatny.
- **Wdrażaj tylko repozytoria, którym ufasz.** Plik Compose może poprosić o pełną kontrolę nad serwerem, a Deply ją da.
- **Ukryj niedokończone aplikacje.** Przy ustawionej domenie serwera nowe aplikacje są publiczne od razu po wdrożeniu.
- **Obserwuj aplikacje z zewnątrz.** Deply pokazuje ich stan w panelu, ale nie wysyła alarmów, więc skieruj na ich adresy zewnętrzny monitoring.

Deply działa na jednym serwerze. Każde konto widzi wszystkie aplikacje: nie ma uprawnień do pojedynczych projektów, automatycznych kopii poza serwerem ani alarmów. Wszystkie znane ograniczenia są w opisie [bezpieczeństwa](SECURITY.pl.md#znane-ograniczenia).

## Uruchomienie lokalne

Potrzebujesz Rusta, Node.js 22 lub nowszego, Dockera i `openssl`. Na Ubuntu `scripts/setup-rootless-docker.sh` zastępuje systemową usługę Dockera wersją rootless, więc nie uruchamiaj go na maszynie, na której działają już kontenery. Potem uruchom `scripts/setup-firewall.sh`, żeby aplikacje nie miały dostępu do Twojej sieci prywatnej i metadanych chmury.

1. Skopiuj `.env.example` do `.env`. Wpisz to samo hasło w `DEPLY_POSTGRES_PASSWORD` i `DATABASE_URL`. Dobre hasło wygeneruje `openssl rand -hex 24`. Klucz szyfrujący sekrety powstaje przy pierwszym starcie w `~/.local/state/deply/secret.key` albo w `DEPLY_SECRET_KEY_FILE`. Trzymaj jego kopię razem z kopią bazy: bez niego Deply się nie uruchomi, a kopii zapasowych nie da się otworzyć. Kopie baz aplikacji są zapisywane w `~/.local/state/deply/backups` albo w `DEPLY_BACKUP_DIRECTORY`. Aby używać domen, ustaw `DEPLY_SERVER_ADDRESS` na publiczny adres IPv4 serwera; Deply zacznie wtedy słuchać na portach 80 i 443.
2. Ustaw `DEPLY_DOCKER_SOCKET`, na przykład na `/run/user/1000/docker.sock`. Docker Desktop nie jest rootless, więc na komputerze deweloperskim ustaw też `DEPLY_ALLOW_ROOTFUL_DOCKER=true`.
3. Zbuduj panel, a potem uruchom PostgreSQL i serwer:

```bash
npm --prefix apps/web ci --ignore-scripts
npm --prefix apps/web run build
docker compose up --detach --wait
set -a && source .env && set +a && cargo run -- server
```

Aby Deply działało na serwerze po wylogowaniu i po restarcie, zbuduj je przez `cargo build --release --locked` i zamiast ostatniego polecenia uruchom `scripts/install-service.sh`. Skrypt instaluje usługę użytkownika systemd, która wznawia Deply, gdy się zatrzyma. Aby zaktualizować Deply, uruchom oba polecenia ponownie.

4. W drugim terminalu wygeneruj kod i otwórz wypisany adres w Chrome lub Firefoksie. Safari może odrzucić bezpieczne ciasteczko sesji na zwykłym `http://localhost`:

```bash
set -a && source .env && set +a && cargo run -- setup
```

5. Załóż konto i wdróż pierwszą aplikację, na przykład `traefik/whoami` z gałęzi `master` na porcie `80`. To samo zrobisz bez panelu poleceniami `curl` z [angielskiego README](README.md#run-it-locally). Tam jest też lista tras API.

## Więcej

- [Architektura i decyzje](docs/architecture.pl.md)
- [Bezpieczeństwo](SECURITY.pl.md)
- [Zasady projektu](CLAUDE.md)

Licencja: [AGPL-3.0-only](LICENSE).
