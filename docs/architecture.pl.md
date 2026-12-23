# Architektura

[English version](architecture.md)

Deply to modularny monolit: jeden plik wykonywalny z panelem, API HTTP i workerem wdrożeń, PostgreSQL na stan i Docker na wszystko, co działa.

```text
klient ──> API Deply ──> PostgreSQL (stan, kolejka zadań, audit log)
                              │
                       worker wdrożeń ──> izolowany BuildKit ──> obraz
                              │
gość ──> Caddy ──> kontener aplikacji (sieć prywatna)
```

## Moduły

| Moduł | Odpowiedzialność |
| --- | --- |
| `core` | Identyfikatory, sprawdzone wartości, maszyna stanów wdrożenia |
| `auth` | Hasła, tokeny, kody startowe, kody dwuskładnikowe, limity prób |
| `database` | Migracje i wszystkie zapytania SQL |
| `compose` | Czyta pliki Compose i wyjaśnia, co nie może działać |
| `git` | Klient GitHub App, zamiana gałęzi GitHub na commit |
| `secrets` | Plik klucza i szyfrowanie z uwierzytelnieniem |
| `runtime` | Trait `ContainerRuntime` i jego implementacja dla Dockera |
| `proxy` | Konfiguracja Caddy i health checki |
| `deployment` | Przebieg wdrożenia, ponowienia, anulowanie, odtwarzanie, sterowanie aplikacją, zdarzenia na żywo |
| `monitoring` | Stan aplikacji, historia CPU i pamięci, zużycie serwera |
| `api` | Trasy HTTP i ochrona żądań |
| `apps/web` | Panel w React, kompilowany do statycznych plików i wbudowany w plik wykonywalny |
| `apps/server` | Konfiguracja, polecenia `server`, `setup`, `reset-password` i `reset-two-factor`, testy e2e |

## Wdrożenie

```text
queued → preparing → building → built → starting → health_checking → switching_traffic → live
```

1. API zapisuje wdrożenie i zadanie w jednej transakcji. Unikalny indeks pozwala na jedno aktywne wdrożenie aplikacji.
2. Worker zamienia gałąź na commit przez GitHub.
3. BuildKit klonuje ten commit i buduje go w jednorazowym kontenerze. Repozytorium nie trafia na dysk serwera poza izolacją.
4. Obraz jest przesyłany strumieniem do Dockera i od tej pory wskazywany po identyfikatorze treści.
5. Kontener startuje w prywatnej sieci aplikacji. Wskazuje na niego osobna trasa Caddy o niezgadywalnej nazwie, używana tylko do health checków.
6. Po poprawnej odpowiedzi w ciągu 60 sekund Caddy przenosi publiczną trasę na nowy kontener. Stary działa jeszcze 5 sekund i się zatrzymuje. Caddy czyta adres każdej aplikacji z pliku, więc nowa wersja tylko podmienia ten plik. Przeładowanie konfiguracji zrywałoby otwarte połączenia; zdarza się tylko przy zmianie listy nazw, na przykład po pierwszym wdrożeniu aplikacji albo dodaniu domeny.
7. Każdy błąd usuwa nowy kontener i zostawia stary. Błędy infrastruktury są ponawiane do 3 razy, a błędy builda i health checku nie.

Zastąpiona wersja ma status `successful`. Każde wdrożenie pamięta własny port i ścieżkę health checku, więc nowe ustawienia działają od następnego wdrożenia i nie ruszają działającej wersji.

Deply sam numeruje wersje: `v0.1.0`, `v0.1.1` i tak dalej. Przywrócenie wersji tworzy nowe wdrożenie ze starym numerem wersji i obrazem, które przechodzi od razu z `preparing` do `starting`.

Wdrożenie można anulować do etapu `switching_traffic`. Worker zatrzymuje build albo nowy kontener, a stara wersja działa dalej.

## Docker Compose

Deply czyta plik w izolacji builda: `compose.yaml`, `compose.yml`, `docker-compose.yaml` albo `docker-compose.yml` w głównym katalogu lub ścieżkę z ustawień.

Właściciel panelu jest właścicielem serwera, więc w aplikacjach ustawionych przez niego Deply przyjmuje to, o co prosi plik, także socket Dockera, katalogi serwera, `privileged` i sieć hosta. Log wymienia ustawienia bez efektu i usługi, które dostają pełną kontrolę nad serwerem.

| Ustawienie | Co robi Deply |
| --- | --- |
| `image`, `build` | Buduje w izolacji albo pobiera przy każdym wdrożeniu. Obrazy przypięte do digestu pobiera raz. Usługa, która używa nazwy `image` budowanej usługi, dostaje ten sam build. |
| `include`, `extends`, `env_file`, `configs`, `secrets` | Działają jak w Compose z plikami z repozytorium. Plik `.env` albo taki, którego nie ma w repozytorium, zastępuje środowisko ustawione w panelu. |
| `${ZMIENNA}` | Bierze wartość ze środowiska ustawionego w panelu. Główna usługa dostaje całe środowisko, pozostałe tylko to, co daje im plik. |
| `volumes` | Nazwane i zewnętrzne wolumeny, katalogi serwera i ścieżki z repozytorium |
| `ports` | Nie są publikowane. Główna usługa dostaje adres na porcie z ustawień, a usługi z listy dodatkowych adresów własne. |
| `networks`, `container_name`, `links` | Jedna prywatna sieć; nazwy i aliasy działają jako adresy |
| `privileged`, `cap_add`, `devices`, `network_mode`, `pid`, `security_opt`, `sysctls`, `ulimits`, `tmpfs`, `extra_hosts` i podobne | Trafiają do Dockera. Bez nich usługa ma mniej uprawnień niż domyślnie w Dockerze. Usługa z adresem zostaje w prywatnej sieci. |
| `restart`, `labels`, `logging`, `deploy`, `mem_limit` | Bez efektu. Każda usługa dostaje limity z ustawień, a wykresy pokazują główną usługę. |

Wdrożenie zatrzymuje się tylko wtedy, gdy plik nie może działać: ma błąd składni, brakuje usługi, wolumenu lub zmiennej albo ścieżka wychodzi poza repozytorium.

Główna usługa to ta z ustawień albo jedyna z `ports`. Gdy jest ich kilka, pierwszeństwo mają budowane z repozytorium, a potem ta, która używa portu z ustawień.

Ścieżka taka jak `./site` leży na jednym wolumenie aplikacji. Każde wdrożenie kopiuje tam pliki z repozytorium, a innych plików i właścicieli istniejących katalogów nie rusza, jak `git pull`. Wszystkie wersje mają te same pliki; po nieudanym wdrożeniu Deply kopiuje z powrotem pliki działającej wersji.

Każda wersja ma własną sieć, więc stare i nowe usługi się nie mieszają. Usługi bez wolumenu startują obok starych, jak każda aplikacja. Usługi, które przechowują dane, mają jedną sieć na całą aplikację, więc ich adresy się nie zmieniają. Taka usługa działa dalej między wersjami i dołącza do sieci nowej. Restartuje się tylko wtedy, gdy zmieni się jej obraz, ustawienia lub zmienne, bo dwie kopie nie mogą pisać do jednego wolumenu. Główna usługa z wolumenem restartuje się zawsze. Gdy nowa wersja zawiedzie, Deply przywraca poprzednią definicję. Nie cofnie jednak zmian, które nowa wersja zrobiła w danych.

Plik i identyfikatory obrazów są zapisane przy wdrożeniu bez wartości zmiennych, więc przywrócona wersja używa obecnego środowiska.

## GitHub

Właściciel łączy GitHub z panelu. Deply wysyła GitHubowi manifest prywatnej aplikacji z odczytem kodu, a GitHub wraca do `/github` w panelu z jednorazowym kodem. Panel przekazuje kod do API, które wymienia go na klucz aplikacji. Potem właściciel wybiera repozytoria na GitHubie.

Przy każdym buildzie Deply pyta, czy aplikacja widzi repozytorium. Jeśli tak, tworzy token ograniczony do tego repozytorium i daje go BuildKitowi; jeśli nie, czyta repozytorium jako publiczne. GitHub nigdy nie musi łączyć się z serwerem, więc działa to z panelem na adresie loopback.

Wdrażanie po pushu też nie wymaga adresu: Deply co minutę pyta o najnowszy commit na gałęzi i wdraża go, jeśli go jeszcze nie widziało. Przywrócenie starszej wersji nie jest cofane, nieudany commit nie jest ponawiany, a zatrzymana aplikacja czeka na uruchomienie. Każde prywatne repozytorium zużywa około 180 zapytań na godzinę z 5000, na które pozwala GitHub, więc można śledzić około 25.

## Prywatne obrazy

Właściciel zapisuje dane logowania do każdego rejestru na ekranie rejestrów. Hasło jest szyfrowane kluczem serwera i związane z adresem rejestru, a API nigdy go nie zwraca. Docker dostaje dane logowania tylko wtedy, gdy obraz pochodzi dokładnie z tego adresu. Buildy dostają wszystkie przez `DOCKER_AUTH_CONFIG`, żeby Dockerfile mógł zaczynać się `FROM` od prywatnego obrazu; BuildKit nie przekazuje ich do kroków `RUN`. Dane, które wygasają po kilku godzinach, jak w Amazon ECR, trzeba zapisywać ponownie.

## Panel

Panel działa pod tym samym adresem co API, z polityką dopuszczającą tylko własne skrypty, style i czcionki. Niczego nie wczytuje z innych serwerów. Ekran zakładania konta to osobny adres wypisywany przez `deply setup`, więc żadna publiczna trasa nie zdradza, czy serwer ma już właściciela.

## Konta

Jedno konto jest właścicielem. Właściciel zakłada inne konta, podając e-mail i pierwsze hasło. Takie konto widzi wszystkie aplikacje, bazy i rejestry, ale dopóki nie włączy logowania dwuskładnikowego, jego sesje otwierają tylko ustawienia własnego logowania. Kontami, domeną serwera i publicznym panelem zarządza tylko właściciel.

Każda aplikacja pamięta dwie rzeczy: czyje połączenie z GitHubem czyta jej repozytorium i czy kontroluje ją właściciel. Wybór repozytorium wiąże aplikację z kontem, które je wybrało. Właściciel kontroluje aplikację, jeśli sam wybrał jej repozytorium i żadne inne konto nie zmieniło potem jej źródła ani zmiennych. Zapisanie ustawień przywraca mu kontrolę, ale tylko nad repozytorium, które sam wybrał.

Przed każdym startem Deply wypisuje ustawienia pliku Compose, które sięgają poza aplikację: katalogi serwera, wolumeny współdzielone, sterowniki wolumenów, urządzenia, `privileged`, dodatkowe uprawnienia, słabsze `security_opt`, inne runtime oraz przestrzenie nazw serwera lub innych kontenerów. Jeśli jakieś są, a właściciel nie kontroluje aplikacji albo nie kontrolował jej przy budowaniu wersji, nic nie startuje i zostaje działająca wersja.

Usunięcie konta kończy jego sesje i kasuje jego połączenie z GitHubem. Aplikacje zostają i tracą powiązanie, więc żadna sama nie przechodzi na połączenie właściciela.

## Środowisko

Zmienne są zapisane jako tekst, a sekrety szyfruje XChaCha20-Poly1305. Klucz leży w osobnym pliku, więc sama kopia bazy niczego nie ujawnia. Każda wartość jest związana z aplikacją i nazwą, więc przeniesiona do innego wiersza nie da się odszyfrować. Przy starcie Deply sprawdza, czy klucz pasuje do bazy, i bez niego nie działa.

Wartości dostaje kontener przy uruchomieniu, a build nigdy. Po zmianie panel proponuje restart. Każda linia wypisana przez aplikację jest maskowana, zanim opuści warstwę kontenerów: znikają wartości, które przy starcie kontenera były sekretami i mają co najmniej 6 znaków.

## Domeny

Nowa domena czeka, aż wszystkie adresy w jej DNS będą adresem tego serwera. Dopiero wtedy Caddy dowiaduje się o niej i prosi Let's Encrypt o certyfikat, więc literówka lub cudza domena nie zużywa limitów. Deply sprawdza DNS co minutę, a certyfikat potwierdza, łącząc się z Caddy i weryfikując go tak jak przeglądarka.

Właściciel może ustawić jedną domenę serwera i skierować na niego `*.example.com`. Każda nowa aplikacja jest wtedy publiczna pod `app.example.com`, a usługa Compose z własnym adresem pod `api-app.example.com`. Gdy nazwę zajął inny projekt, adres zawiera też projekt: `app-project.example.com`. To zwykłe domeny, które Deply sam dodaje i usuwa, więc sprawdzanie DNS i certyfikaty działają tak samo. Aplikacje utworzone przed ustawieniem domeny zostają prywatne, dopóki właściciel ich nie upubliczni, a każdą aplikację można ukryć. Nazwy `deply` i `deply-check` są zarezerwowane. Każdy adres ma własny certyfikat, a Let's Encrypt wydaje około 50 nowych tygodniowo na zarejestrowaną domenę. Bez domeny panel proponuje adres testowy, na przykład `203-0-113-10.sslip.io`. To darmowa publiczna usługa, która zamienia nazwę na adres serwera. Z `sslip.io` korzysta wiele osób, więc przeglądarki uznają ich strony za powiązane z Twoimi; do prawdziwych aplikacji użyj własnej domeny.

Każda aplikacja dostaje swój adres w `DEPLY_URL`, a adresy usług w `DEPLY_URL_USŁUGA`. Wartości ustawione przez właściciela mogą je zawierać, na przykład `${DEPLY_URL_API}/v1`.

Adresy lokalne i trasy health checków działają na osobnym porcie loopback i nie są dostępne przez porty 80 i 443. Panel zostaje na adresie loopback; otwórz go przez tunel SSH.

Z domeną serwera i logowaniem dwuskładnikowym właściciel może też upublicznić panel pod `deply.example.com`. Caddy przekazuje wtedy żądania do gniazda Unix w `~/.local/state/deply/panel`, które dostaje tylko kontener proxy. Deply odpowiada przez nie tylko pod tym adresem, adres gościa bierze od Caddy, a przy każdym żądaniu sprawdza w bazie, czy panel nadal jest publiczny. Logowania dwuskładnikowego nie da się wyłączyć, dopóki panel jest publiczny, a `deply reset-two-factor` ukrywa panel.

## Bazy danych

Każda baza to osobny kontener PostgreSQL 17 z własnym wolumenem, ograniczony do 512 MB pamięci i jednego rdzenia. Nie ma opublikowanego portu. Połączenie aplikacji dołącza bazę do prywatnej sieci tej aplikacji i dodaje zaszyfrowany `DATABASE_URL`; rozłączenie usuwa jedno i drugie. Połączyć można tylko aplikacje z tego samego projektu, każdą z jedną bazą.

Aplikacje używają roli `app`, która jest właścicielem bazy `app`, ale nie jest superużytkownikiem. Superużytkownik nie ma hasła i działa tylko wewnątrz kontenera. Deply nigdy nie wykonuje poleceń administracyjnych wewnątrz bazy aplikacji.

Jeden proces roboczy przygotowuje bazy, tworzy kopie i je przywraca. Jego zadania to wiersze w PostgreSQL, więc po restarcie są kontynuowane. Kopia to skompresowany `pg_dump`, szyfrowany podczas zapisu w blokach związanych z kopią i pozycją, więc zmieniony, skrócony lub przestawiony plik się nie otworzy. Kopie powstają codziennie o 03:00 UTC, a zostaje 7 ostatnich każdego rodzaju (codzienne, ręczne, przed przywróceniem). Pominięta kopia powstaje po starcie, a nieudana jest powtarzana co godzinę.

Przywracanie najpierw sprawdza cały plik i wczytuje go do nowej bazy obok obecnej. Potem Deply rozłącza aplikacje, tworzy kopię obecnych danych i zamienia obie bazy w jednej transakcji. Jeśli wcześniej coś się nie uda, obecne dane zostają na miejscu.

## Dane aplikacji

Właściciel może na żądanie skopiować dane aplikacji Compose. Deply wstrzymuje wszystkie kontenery, które używają jej wolumenów, więc wszystkie są kopiowane z tego samego momentu, zapisuje je jako jedno archiwum `tar` zaszyfrowane tak jak kopie baz i wznawia kontenery. Kopia zawiera nazwane wolumeny aplikacji i pliki, które zapisuje ona obok pliku Compose. Nie zawiera wolumenów współdzielonych ani folderów serwera, bo mogą ich używać inne programy. Panel pokazuje, co pominięto. Kopia nie zaczyna się, gdy na dysku jest mniej wolnego miejsca, niż zajmują dane.

Przywracanie sprawdza cały plik, zatrzymuje aplikację, tworzy kopię obecnych danych, zamienia zawartość wolumenów i uruchamia aplikację ponownie. Jeśli archiwum nie da się rozpakować, wracają obecne dane. Kroki są zapisane w PostgreSQL: po awarii Deply kończy przywracanie, zanim uruchomi aplikację lub nowe wdrożenie, i wznawia kontenery, które zostały wstrzymane.

Właściciel może pobrać każdą kopię. Deply odszyfrowuje ją w trakcie wysyłania, więc plik otworzy się bez Deply: kopie baz czyta `pg_restore`, a kopie aplikacji `tar`.

## Usuwanie

Usunięcie aplikacji kasuje jej kontenery, sieci, wolumeny i pliki kopii, a na końcu jej wiersze w PostgreSQL w jednej transakcji. Gdy któryś krok się nie uda, aplikacja zostaje w panelu i właściciel usuwa ją ponownie, bo każdy krok można powtórzyć. Nie da się usunąć aplikacji w czasie wdrożenia, tworzenia kopii ani przywracania. Jej obrazy znikają przy najbliższym sprzątaniu, które zaczyna się od razu. Bazę można usunąć dopiero po rozłączeniu wszystkich aplikacji. Projekt znika razem z ostatnią aplikacją lub bazą. Każde usunięcie zostaje w audit logu.

## Zdarzenia na żywo

`/api/v1/ws` wysyła zmiany wdrożeń, linie logu builda i zmiany aplikacji. Wymaga sesji i nagłówka `Origin` panelu, a po końcu sesji zamyka się w ciągu 15 sekund. Klient, który nie nadąża, jest rozłączany i wczytuje aktualny stan od nowa.

`/api/v1/apps/{id}/logs` to osobne połączenie z tymi samymi kontrolami. Wysyła ostatnie 500 linii aktywnego kontenera, potem nowe, a po wdrożeniu przechodzi na kolejną wersję. Deply nie zapisuje tych linii: Docker trzyma je do usunięcia kontenera.

Limit CPU większy niż liczba rdzeni serwera jest do niej obniżany, więc Deply działa też na serwerze z jednym rdzeniem.

Kontenery są mierzone co 10 sekund. Ostatnia godzina jest w pamięci i znika po restarcie Deply.

## Miejsce na dysku

Po każdym wdrożeniu i przy starcie Deply usuwa niepotrzebne już obrazy, które zbudował. Dla każdej aplikacji zostawia działającą wersję i 3 wcześniejsze; starsze zostają w historii, ale nie da się ich przywrócić. Pobrany obraz jest usuwany tylko wtedy, gdy nowszy przejął jego tag i nie używa go żadna zachowana wersja. Obrazów, których Deply nie zbudował ani nie pobrał, nigdy nie rusza. Build lub pobieranie zatrzymuje się, gdy wolne jest mniej niż 2 GB, więc nie zabierze miejsca działającym aplikacjom.

## Odtwarzanie

Przy starcie Deply przywraca przerwane zadania do kolejki, usuwa niedokończone kontenery, uruchamia brakujące aplikacje i ładuje trasy Caddy. Po restarcie serwera Docker może nadać usłudze z danymi adresy w innej kolejności; Deply to wykrywa i uruchamia ją ponownie, najpierw w jej własnej sieci. Na serwerze Deply działa jako usługa użytkownika systemd, którą instaluje `scripts/install-service.sh`. Blokada w PostgreSQL pozwala na jeden serwer na bazę.

## Decyzje

| Decyzja | Wybór | Powód |
| --- | --- | --- |
| Dostęp do Dockera | Rootless Docker | Grupa `docker` jest równoważna rootowi |
| Buildy | Jednorazowy kontener BuildKit na build | Izolacja jest ważniejsza niż cache |
| Sieć builda | Internet w osobnej sieci | Build musi pobrać zależności |
| Reverse proxy | Caddy | Później automatyczne HTTPS, bez socketu Dockera |
| Pierwszy start | Jednorazowy kod, tylko loopback | Nikt inny nie przejmie serwera pierwszy |
| Źródła Git | Tylko repozytoria na github.com | Brak SSRF |
| Prywatne repozytoria | GitHub App tworzona przez każde konto z manifestu | Sam odczyt, tylko wybrane repozytoria, bez wspólnego sekretu Deply i bez publicznej trasy |
| Logowanie przez GitHub | Brak | Skradzione konto GitHub nie może otwierać serwera |
| Panel | React i Vite wbudowane w plik wykonywalny | Jeden adres, bez CORS, bez Node.js na serwerze |
| Języki panelu | Angielski i polski | Wybór według przeglądarki, pamiętany na urządzeniu |
| Nieukończone sekcje | Ukryte | Żadnych martwych linków |
| Wersje | Deply numeruje je sam | Działa bez tagów Git i nic nie zapisuje na GitHubie |
| Dane na żywo | WebSocket | Jeden kanał na statusy i logi |
| Metryki | Ostatnia godzina w pamięci | Bez ciągłych zapisów do bazy |
| Klucz sekretów | Osobny plik dostępny tylko dla Deply | Skradziona kopia bazy jest bez niego bezużyteczna |
| Porty 80 i 443 | `ip_unprivileged_port_start=80` ustawiane przez skrypt | Działa z rootless Dockerem bez reguł firewalla |
| Instalacja | Jeden skrypt, który pobiera wydanie i sprawdza jego podpis Sigstore z procesu wydawania tego repozytorium | Podmieniony plik zostanie odrzucony nawet po przejęciu strony wydań |
| Logowanie dwuskładnikowe | Kody z aplikacji uwierzytelniającej, a po zgubieniu telefonu `deply reset-two-factor` na serwerze | Właściciel zawsze ma dostęp przez SSH, więc nie trzeba pilnować kodów zapasowych |
| Inne konta | Widzą wszystko, mają własny GitHub i wymagane logowanie dwuskładnikowe | Proste zasady dla kilku zaufanych osób, a GitHub właściciela zostaje prywatny |
| Dostęp Compose do serwera | Tylko w aplikacjach, które kontroluje właściciel | Inaczej inne konto mogłoby odczytać każdy sekret i klucz GitHub |
| Usuwanie | Znika wszystko, także kopie, po wpisaniu nazwy | Nic nie zajmuje dysku i nie da się odczytać po usunięciu przez właściciela |
| Zapomniane hasło | `deply reset-password` na serwerze wypisuje losowe hasło | Działa bez e-maila i bez publicznej trasy |
| Kopie baz | Na serwerze, zaszyfrowane kluczem sekretów | Nie potrzeba innej usługi. Nie chronią przed utratą serwera; kopie poza nim dojdą później |
| Przywracanie kopii | Zawsze najpierw kopia obecnego stanu | Zły wybór można cofnąć |
| Licencja | AGPL-3.0-only | Hostowane modyfikacje pozostają otwarte |
| Zmiany | Pull requesty do chronionego `main` | Nic nie wchodzi bez zielonego CI |

Rootless BuildKit w rootless Dockerze wymaga co najmniej 165536 podrzędnych identyfikatorów użytkownika. Dodaje je `scripts/setup-rootless-docker.sh`.
