# Likes Sync на сервере

[English](SERVER.md) · **Русский**

Режим сервера — та же программа `likes-sync`, запущенная командой `likes-sync server`:
без окна и без значка в трее, поэтому графическое окружение не нужно. Она синхронизирует лайки по расписанию, сортирует картинки и отдаёт [веб-API](API.ru.md)
и веб-интерфейс: те же страницы, что в окне программы (обзор, библиотека, источники,
хранилище, настройки), с раскладкой для телефона. В настройках браузерной версии
меняется пароль и создаются токены для скриптов.

Программа говорит только по HTTP. Ставьте её за nginx, Caddy или другой прокси с
HTTPS. Вход закрыт паролем и токенами самой программы, отдельная авторизация на
прокси не нужна.

## Что нужно

- Linux x86_64 с glibc 2.39 или новее: Debian 13, Ubuntu 24.04 и новее. Либо Docker.
- Архив `LikesSync-<версия>-linux-x64.tar.gz` — тот же, что для компьютера.
- Пакеты `ca-certificates`, `libdbus-1-3`, `libxcb1`, `libxkbcommon0` и
  `libxkbcommon-x11-0`. Последние три — небольшие библиотеки, нужные окну
  программы. Без них она не запустится даже в режиме сервера; X-сервер, GTK и
  WebKit не нужны.
- До 1 ГБ на диске под модели. Объём загрузки зависит от выбранных ИИ-функций:
  ничего, ~75 МБ (базовые) или ~600 МБ (полные), с HuggingFace и GitHub.

## Настройка через окружение

| Переменная | По умолчанию | Что задаёт |
|---|---|---|
| `LIKES_SYNC_LISTEN` | `127.0.0.1:8790` | адрес и порт |
| `LIKES_SYNC_PUBLIC_URL` | — | адрес, который открывают люди, например `https://likes.example.com`. За прокси обязателен: без него программа отклонит запросы с этим именем (421). С `https` cookie сессии получает флаг Secure |
| `LIKES_SYNC_TRUSTED_PROXIES` | `127.0.0.0/8,::1` | прокси, от которых программа верит `X-Forwarded-For` и `X-Forwarded-Proto`. Нужно, чтобы блокировка после неверных паролей касалась одного клиента, а не всех |
| `LIKES_SYNC_CONFIG_DIR` | `~/.config/likes-sync` | папка с `settings.toml` |
| `LIKES_SYNC_DATA_DIR` | `~/.local/share/likes-sync` | база, секреты, модели |
| `LIKES_SYNC_STORAGE_DIR` | `~/Pictures/LikesSync` | папка для картинок, пока она не задана в настройках |
| `LIKES_SYNC_SECRET_KEY_FILE` | — | файл ключа, которым шифруются токены сервисов, cookie и пароль (`secrets.bin`). Если файла нет, программа создаст его с правами 0600 |
| `RUST_LOG` | `info` | подробность журнала |

Журнал пишется в stderr, то есть в journald или `docker logs`. Пароли, токены и
cookie в журнал не попадают.

На сервере обычно нет хранилища паролей (GNOME Keyring). Без
`LIKES_SYNC_SECRET_KEY_FILE` файл `secrets.bin` хранится незашифрованным, с доступом
только для владельца, и программа предупреждает об этом в журнале. Ключ надёжнее
держать отдельно от данных: в systemd через `LoadCredential`, в Docker через secrets.

`likes-sync server check` показывает, какие адреса и папки программа возьмёт.

## Пароль и токены

```bash
likes-sync server password                    # спросит пароль в терминале
printf '%s\n' "$PASS" | likes-sync server password   # или прочитает строку из stdin
likes-sync server token create backup --read-only     # токен покажется один раз
likes-sync server token list
likes-sync server token revoke 1a2b3c4d
```

Без пароля `likes-sync server` не запустится. Команды меняют `secrets.bin`, и
запущенный сервер сразу это видит. Новый пароль завершает все сессии в браузерах.

Команды должны работать с теми же переменными окружения, что и сервер (папка
данных и файл ключа).

## Первый запуск

Откройте веб-интерфейс и войдите. На новой установке он проведёт по трём шагам:
знакомство, вход в сервис и выбор ИИ-функций (нет, базовые, полные). Пока шаги не
пройдены, сервер ничего не скачивает и не синхронизирует по расписанию. Без
браузера то же делает запрос к API, см. [API.ru.md](API.ru.md#настройки).

Если настройки, вход в сервисы или картинки уже есть, шагов не будет.

## Windows

Режим сервера работает и в Windows: `likes-sync.exe server`. Программа оконная,
поэтому командная строка не ждёт её завершения и вывод смешивается с приглашением.
Запускайте команды так, чтобы она ждала:

```bat
start /wait likes-sync.exe server password
```

В PowerShell: `Start-Process likes-sync.exe -ArgumentList "server","password" -Wait -NoNewWindow`.

Журнал сервера в Windows пишется в `%LOCALAPPDATA%\likes-sync\logs`.

## systemd

```bash
sudo useradd --system --home-dir /var/lib/likes-sync --shell /usr/sbin/nologin likes-sync
sudo mkdir -p /opt/likes-sync /etc/likes-sync
sudo tar -xzf LikesSync-*-linux-x64.tar.gz -C /opt/likes-sync --strip-components=1
sudo cp /opt/likes-sync/server/likes-sync.service /etc/systemd/system/
sudo cp /opt/likes-sync/server/server.env.example /etc/likes-sync/server.env
sudoedit /etc/likes-sync/server.env              # LIKES_SYNC_PUBLIC_URL
sudo systemctl daemon-reload

# пароль: от имени пользователя службы, с её папками
sudo systemd-run --pty --uid=likes-sync -p StateDirectory=likes-sync \
  -E LIKES_SYNC_DATA_DIR=/var/lib/likes-sync/data \
  -E LIKES_SYNC_SECRET_KEY_FILE=/var/lib/likes-sync/secret.key \
  /opt/likes-sync/likes-sync server password

sudo systemctl enable --now likes-sync
journalctl -u likes-sync -f
```

Все данные лежат в `/var/lib/likes-sync`: `config`, `data`, `pictures` и ключ.
Чтобы хранить картинки в другом месте, добавьте папку в `ReadWritePaths=` в файле
службы и укажите её в настройках.

## Docker

```bash
cd likes-sync            # корень репозитория
docker compose -f packaging/server/docker-compose.yml build
docker compose -f packaging/server/docker-compose.yml run --rm likes-sync password
docker compose -f packaging/server/docker-compose.yml up -d
```

Перед запуском поменяйте `LIKES_SYNC_PUBLIC_URL` в `docker-compose.yml`. Данные
хранятся в томах `likes-data` (`/data`) и `likes-pictures` (`/pictures`). Порт
открыт только для этой машины (`127.0.0.1:8790`): к нему подключается прокси.
Программа в контейнере работает от пользователя с uid 10001. Если монтируете свою
папку для картинок, дайте этому пользователю права на запись в неё. То же
относится к отдельной папке сервиса, которая выбирается на его странице: сначала
подключите её к контейнеру, например как `/pixiv`.

Токены в Docker: `docker compose … exec likes-sync likes-sync server token create cron`.

## Прокси

Примеры: `nginx.conf` и `Caddyfile` (в архиве лежат в папке `server`,
в репозитории — в `packaging/server`). Прокси должен:

- передавать имя сервера (`Host`);
- передавать `X-Forwarded-For` и `X-Forwarded-Proto`;
- не буферизовать `/api/v1/events`: в nginx `proxy_buffering off`, хотя программа
  и так отвечает `X-Accel-Buffering: no`.

Basic auth на прокси не нужен: всё, кроме `/healthz` и страницы входа, требует
пароль или токен.

## Вход в Reddit, X и Pixiv

На сервере нет окна, где можно войти в аккаунт. Поэтому вход выполняется через cookie
из браузера, где вы уже вошли:

1. Откройте reddit.com, x.com или pixiv.net в браузере на своём компьютере и войдите.
2. Откройте инструменты разработчика (F12) → «Приложение» (Application) → Cookies.
3. Скопируйте значения:
   - Reddit: `reddit_session`;
   - X: `auth_token`, `ct0` и `twid`;
   - Pixiv: `PHPSESSID` (у вошедшего аккаунта начинается с номера и знака `_`).
4. Вставьте их в веб-интерфейсе: «Источники» → сервис → «Вход с cookie из браузера».
   Или отправьте программе сами:

```bash
curl -X PUT https://likes.example.com/api/v1/sources/x/cookies \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"cookies": {"auth_token": "…", "ct0": "…", "twid": "…"}}'
```

Программа сначала спросит у сервиса имя пользователя. Если сервис отверг cookie,
они не сохранятся и вы получите ошибку. Если сервис не ответил по другой причине
(сеть, изменения на его стороне), cookie сохранятся, а имя появится позже.
Эти cookie дают полный доступ к аккаунту, поэтому передавайте их только по HTTPS.
Когда вы выйдете из аккаунта в браузере, они перестанут работать: для сервера
удобнее войти в отдельном окне браузера (приватном) и закрыть его, не выходя.

Ограничения:

- **Одноразовые ссылки Reddit** на сервере не работают. Страница входа по ссылке
  выполняет скрипты и проверку от ботов, а без браузера их не пройти. Откройте
  ссылку в своём браузере и передайте cookie, как описано выше.
- Для Reddit и X вход через OAuth доступен только на компьютере с браузером.

## Вход в Tumblr

Браузер нужен только на устройстве пользователя. Серверу не нужен публичный адрес
возврата. Открывать порт 65010 на сервере не требуется.

1. В [настройках приложения Tumblr](https://www.tumblr.com/oauth/apps) укажите
   `http://localhost:65010/callback` как адрес перенаправления OAuth 2.
2. Откройте веб-интерфейс Likes Sync по HTTPS или через локальный туннель,
   войдите по паролю и перейдите в **Источники → Tumblr**.
3. Введите OAuth Consumer Key, нажмите **Получить ссылку**, затем **Открыть Tumblr**.
4. Разрешите доступ. Если на этом компьютере запущен обновлённый Likes Sync,
   нажмите **Скопировать URL возврата**. Если браузер не смог открыть localhost,
   скопируйте адрес целиком из адресной строки, включая параметры после `?`.
5. Вернитесь в исходную вкладку, вставьте URL возврата и Secret Key,
   нажмите **Подключить Tumblr**. Убедитесь, что в карточке появился статус
   «Подключён».

Ссылка привязана к сессии, действует 10 минут и заменяется при получении новой.
Если срок истёк или обмен кода не удался, нажмите **Начать заново** и получите
новую ссылку. Не отправляйте URL и Secret Key другим людям. После входа сервер
обновляет токены самостоятельно.

## Программа на компьютере

Веб-сервер есть и в обычном режиме: «Настройки» → «Веб-сервер». Там он выключен
по умолчанию, слушает только этот компьютер, а с включённым «Доступ из домашней
сети» — и другие устройства в сети. После входа по паролю доступно всё, как на
сервере, но по HTTP без шифрования: включайте доступ из сети только дома.
