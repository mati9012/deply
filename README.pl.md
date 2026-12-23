# Deply

**Wdrażaj aplikacje, nie infrastrukturę.**

[English version](README.md)

Deply to samodzielnie hostowana platforma wdrożeń na własny VPS. Wskazujesz repozytorium Git z Dockerfile, a Deply buduje obraz w izolacji, uruchamia kontener, czeka na health check i dopiero wtedy kieruje do niego ruch.

> Deply jest na wczesnym etapie. Rdzeń działa i jest sprawdzony e2e. Nie używaj go na produkcji.

## Co już działa

- Panel po polsku i angielsku, na komputer i telefon, wbudowany w plik serwera
- Konto właściciela zakładane jednorazowym kodem, sesje i audit log
- Projekty i aplikacje
- Wdrożenia z publicznych i prywatnych repozytoriów GitHub z Dockerfile, wybranych z listy albo wklejonych jako link
- Wdrażanie nowych commitów w około minutę po pushu, włączane osobno dla każdej aplikacji
- Kilka usług z pliku Docker Compose: główna dostaje adres, wybrane własne, a pozostałe są w prywatnej sieci
- Buildy w jednorazowym kontenerze BuildKit bez uprawnień, z limitem CPU, pamięci i czasu
- Przełączanie bez przerwy: wersja, która nie przejdzie health checku, nigdy nie dostaje ruchu
- Historia wdrożeń, logi builda i zdarzenia na żywo przez WebSocket
- Przywracanie wcześniejszej wersji bez builda, anulowanie wdrożenia
- Zatrzymywanie, uruchamianie i restart aplikacji
- Wgrywanie pliku `.env`; czyta go przeglądarka, a wartości zapisują się jako sekrety
- Zmienne środowiskowe i zaszyfrowane sekrety, których nie da się odczytać z powrotem
- Logi aplikacji na żywo z wyszukiwaniem i poziomami, z zamaskowanymi sekretami
- Jedna domena serwera: każda nowa aplikacja dostaje własny adres HTTPS, na przykład `app.example.com`
- Własne domeny ze sprawdzaniem DNS i automatycznymi certyfikatami HTTPS
- Bazy PostgreSQL w prywatnych sieciach, z codziennymi szyfrowanymi kopiami i przywracaniem
- Kopie danych aplikacji Compose na żądanie, z przywracaniem i pobieraniem
- CPU i pamięć każdej aplikacji i bazy z ostatniej godziny oraz zużycie serwera
- Odtwarzanie aplikacji i przerwanych wdrożeń po restarcie

## Czego jeszcze nie ma

Usuwanie aplikacji i baz danych oraz automatyczne kopie poza serwerem.

## Instalacja

Potrzebujesz serwera z Ubuntu 22.04 lub nowszym, na którym nic jeszcze nie działa w Dockerze. Uruchom na nim:

```bash
curl -fsSL https://github.com/mati9012/deply/releases/latest/download/install.sh -o install.sh && sudo bash install.sh
```

Skrypt sprawdza, czy wydanie zbudowało to repozytorium na GitHubie, zakłada użytkownika `deply` bez uprawnień administratora, instaluje rootless Dockera, PostgreSQL i firewall, a potem uruchamia Deply. Na końcu wypisuje, jak otworzyć panel, i kod startowy. Panel jest dostępny tylko przez tunel SSH, dopóki nie upublicznisz go w panelu, co wymaga domeny serwera i logowania dwuskładnikowego. Jeśli aplikacje mają być publiczne, otwórz porty 80 i 443 w firewallu dostawcy.

Aby zaktualizować Deply, uruchom to samo polecenie. Ustawienia i dane zostają, a przed zmianą baza zapisuje się do `/home/deply/.local/state/deply/before-update.sql`. Nowy kod startowy:

```bash
sudo -iu deply bash -c 'set -a; . ~/deply/.env; ~/.local/bin/deply setup'
```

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
