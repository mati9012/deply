# Bezpieczeństwo

[English version](SECURITY.md)

## Zgłaszanie podatności

Użyj przycisku **Report a vulnerability** w zakładce Security tego repozytorium. Nie zakładaj publicznego issue. Wspierany jest tylko najnowszy `main`.

## Model zagrożeń

Deply zakłada, że klienci API, repozytoria, pliki Dockerfile, zbudowane obrazy i działające aplikacje mogą być wrogie. Ufa administratorowi serwera, PostgreSQL, demonowi Dockera oraz przypiętym obrazom Caddy, PostgreSQL i BuildKit.

## Zabezpieczenia

| Zagrożenie | Zabezpieczenie |
| --- | --- |
| Przejęcie świeżego serwera | Rejestracja wymaga 60-bitowego kodu utworzonego na serwerze. Kod działa raz, przez 10 minut i 5 prób. API słucha tylko na adresie loopback. |
| Kradzież i zgadywanie haseł | Argon2id, 10 prób na minutę z adresu, ta sama praca dla nieznanych adresów e-mail. Zmiana hasła wymaga obecnego hasła, a przy logowaniu dwuskładnikowym także kodu, i kończy wszystkie inne sesje. `deply reset-password` działa tylko na serwerze |
| Logowanie skradzionym hasłem | Opcjonalne logowanie dwuskładnikowe z kodami z aplikacji uwierzytelniającej. Kod działa raz, każde konto ma 10 prób na 15 minut, a włączenie kończy pozostałe sesje |
| Kradzież sesji | Losowe 256-bitowe tokeny zapisane jako SHA-256, ciasteczka `__Host-` z `HttpOnly`, `Secure` i `SameSite=Strict`, limit 24 godzin bezczynności i 7 dni łącznie |
| CSRF i DNS rebinding | Sprawdzanie nagłówków `Origin`, `Sec-Fetch-Site` i `Host` |
| SSRF | Repozytoria tylko w postaci `owner/name` na github.com. Przekierowania nie są śledzone. |
| Dostęp do prywatnych repozytoriów | Prywatna GitHub App właściciela z samym odczytem wybranych repozytoriów. Jej klucz jest szyfrowany tak jak sekrety aplikacji. Każdy build dostaje token do jednego repozytorium, wysyłany tylko do github.com, ukryty w logu i unieważniany po buildzie. |
| Kradzież haseł do rejestrów | Szyfrowane jak sekrety aplikacji, API nigdy ich nie zwraca. Każde trafia tylko do swojego rejestru, a kroki `RUN` w buildzie ich nie widzą. |
| Konto, które nie jest właścicielem | Zakłada je właściciel swoim hasłem i kodem. Dopóki konto nie włączy logowania dwuskładnikowego, API odpowiada mu tylko na żądania o nim samym. Nie może wyłączyć logowania dwuskładnikowego, zarządzać kontami ani zmieniać domeny serwera i publicznego panelu |
| GitHub innego konta | Każde połączenie należy do jednego konta. Repozytorium jest czytane połączeniem konta, które je wybrało, a wybór innego repozytorium zmienia to konto. Usunięcie konta kasuje jego połączenie, a jego aplikacje czytają tylko publiczne repozytoria, dopóki ktoś nie zapisze ich ustawień |
| Przejęcie serwera z innego konta | Aplikacja dostaje dostęp do serwera tylko wtedy, gdy jej repozytorium wybrał właściciel i żadne inne konto nie zmieniło potem jej źródła ani zmiennych. Deply sprawdza to przed każdym startem. Inne konta nie mogą zmieniać źródła i zmiennych aplikacji, która ma taki dostęp |
| Podrobione połączenie z GitHubem | Losowa jednorazowa wartość, ważna godzinę, wiąże odpowiedź GitHuba z żądaniem z panelu |
| Błędy w pliku Compose | O tym, co wolno plikowi, decyduje właściciel, więc nie jest to granica: patrz ograniczenia niżej. Bez dodatkowych ustawień usługa dostaje krótką listę uprawnień i `no-new-privileges`. Ścieżki nie wychodzą poza repozytorium, porty nie są publikowane, a log wymienia każdą usługę, która dostaje pełną kontrolę nad serwerem. Proxy nie jest w sieci z nazwami usług, więc usługa nie przejmie ruchu innej aplikacji samą nazwą. |
| Wrogi Dockerfile | Jednorazowy rootless BuildKit w osobnej sieci, bez socketu Dockera, ścieżek hosta i sekretów serwera, z limitem 2 GB pamięci, najwyżej 2 CPU, 1024 procesów i 15 minut |
| Obraz podszywający się pod inny | Obrazy uruchamiane po identyfikatorze treści, a własne obrazy Deply przypięte do digestów |
| Skradziona kopia bazy | Sekrety aplikacji są zaszyfrowane kluczem z osobnego pliku z prawami 600. API nigdy ich nie zwraca. |
| Dostęp do baz | Brak opublikowanych portów, osobna sieć na aplikację, losowe 256-bitowe hasła i rola bez praw superużytkownika. Połączenia tylko w obrębie projektu. |
| Skradziona lub zmieniona kopia zapasowa | Kopie są szyfrowane i uwierzytelniane tym samym kluczem, w plikach z prawami 600. Zmieniony plik jest odrzucany, zanim Deply ruszy dane. |
| Usunięcie przez pomyłkę | Panel wymaga wpisania nazwy aplikacji lub bazy. Bazy nie da się usunąć, gdy używa jej aplikacja albo trwa kopia. Każde usunięcie trafia do audit logu |
| Nadużycie domen | Certyfikat jest zamawiany dopiero, gdy DNS wskazuje na ten serwer. Nieznane nazwy dostają 404, a trasy lokalne nie są dostępne publicznie. |
| Przejęta aplikacja | Osobna sieć na aplikację, brak wystawionych portów, tylko uprawnienia `CHOWN`, `SETGID` i `SETUID`, `no-new-privileges` oraz limity pamięci, CPU i procesów |
| Przejęcie ruchu | API administracyjne Caddy słucha tylko wewnątrz kontenera Caddy |
| Ucieczka z kontenera | Wymagany rootless Docker. Deply nie wystartuje z demonem działającym jako root, chyba że zezwala na to flaga deweloperska. |
| Łańcuch dostaw | Zablokowane wersje zależności, `cargo deny`, przypięte obrazy i akcje, skanowanie sekretów |

Testy e2e sprawdzają większość z nich, próbując je złamać.

## Znane ograniczenia

- Buildy i aplikacje mają dostęp do całego internetu. `scripts/setup-firewall.sh` blokuje sieci prywatne i metadane chmury, w których mogą być klucze do konta; bez niego są osiągalne. Wyjątki wpisz w `~/.config/deply/allowed-networks`, po jednej sieci w wierszu, a po zmianie uruchom `~/.config/deply/firewall.sh`. Reguły nie obejmują usługi z `network_mode: host`, która używa sieci samego serwera, a usługa z socketem Dockera może je obejść.
- Z rootless Dockerem wszyscy goście publicznego panelu mają ten sam adres, więc zgadywanie przez jednego z nich może na minutę zablokować logowanie pod publicznym adresem. Logowanie przez tunel SSH ma osobny limit.
- Kontenery builda działają bez domyślnych profili seccomp i AppArmor, bo rootless BuildKit musi tworzyć przestrzenie nazw. Zewnętrzną granicą jest rootless Docker.
- Kto kontroluje demona Dockera lub działa jako użytkownik Deply, odczyta sekrety aplikacji, bo kontenery potrzebują ich jawnie. Aplikacja może też wypisać własne sekrety w postaci, której Deply nie rozpozna.
- Każdy lokalny użytkownik serwera może słuchać na portach od 80 wzwyż, bo wymaga tego rootless Docker.
- Usługi z pliku Compose mogą się ze sobą łączyć bez ograniczeń i dostają też uprawnienia `DAC_OVERRIDE` i `FOWNER`, bo oficjalne obrazy baz potrzebują ich do przygotowania wolumenów.
- Przy ustawionej domenie serwera nowe aplikacje są w internecie od razu po wdrożeniu, a certyfikaty ujawniają ich nazwy. Aplikację bez logowania albo z niedokończoną instalacją ukryj przed wdrożeniem.
- Plik Compose może poprosić o socket Dockera, `privileged`, katalogi serwera albo sieć hosta, a Deply je da. Taka usługa odczyta dane i sekrety każdej aplikacji i samego Deply. Kto może wypchnąć zmiany na wdrażaną gałąź, może więc przejąć użytkownika, na którym działa Docker. Wdrażaj tylko repozytoria, którym ufasz.
- Obrazy mogą pochodzić z dowolnego rejestru, więc plik Compose może skłonić Dockera do łączenia się z adresami w Twojej sieci.
- Dockerfile każdej aplikacji może zacząć się od dowolnego prywatnego obrazu, który da się odczytać zapisanymi danymi logowania.
- Wartości z `configs` i `secrets` są zapisywane w kontenerze i zostają w nim do jego usunięcia.
- Kopie wolumenów z pliku Compose powstają tylko na żądanie. Wolumeny nie mają limitu rozmiaru i zostają na serwerze po usunięciu usługi z pliku. Znikają razem z usuniętą aplikacją.
- Każde konto widzi i może zmieniać wszystkie aplikacje, bazy, kopie i dane logowania do rejestrów, a sekret odczyta, wdrażając kod, który go wypisze. Zakładaj konta tylko osobom, którym ufasz w tym wszystkim.
- Usunięcie aplikacji lub bazy kasuje z serwera także jej kopie. Tego nie da się cofnąć. Zostają wolumeny współdzielone i foldery serwera, których używał plik Compose.
- Dockerfile może w czasie builda odczytać token do własnego repozytorium. Token czyta tylko to repozytorium. Po anulowanym buildzie nie jest unieważniany i wygasa w ciągu godziny.
- Build nie ma własnego limitu miejsca. Buildy i pobieranie obrazów zatrzymują się, gdy na serwerze zostaje mniej niż 2 GB wolnego miejsca.
- Licznik prób jest w pamięci i liczy po adresie sieciowym. Za reverse proxy wszyscy klienci mieliby jeden adres.
- Kopie leżą na tym samym serwerze co dane, więc nie pomogą po utracie całego serwera. Pobierz te, których potrzebujesz.
- Pobrana kopia nie jest zaszyfrowana. Zawiera wszystkie dane, także hasła i klucze zapisane przez aplikację.
- Miejsce zajmowane przez bazy nie ma limitu.
- Domyślne pule adresów Dockera pozwalają na około 30 sieci na serwer. Każda aplikacja i każda baza zajmuje jedną, a aplikacja z pliku Compose dwie, jeszcze jedną dla usług z danymi i jedną w czasie wdrożenia.
