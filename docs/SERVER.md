# Likes Sync на сервере

`likes-server` — Likes Sync без экрана: без значка в трее, без окон и без GTK.
Он синхронизирует лайки по расписанию, сортирует картинки и отдаёт [веб-API](API.md)
и веб-интерфейс: те же страницы, что в окне программы (обзор, библиотека, аккаунты,
хранилище, настройки), с раскладкой для телефона. В настройках браузерной версии
меняется пароль и создаются токены для скриптов.

Программа говорит только по HTTP. Ставьте её за nginx, Caddy или другой прокси с
HTTPS. Вход закрыт паролем и токенами самой программы, отдельная авторизация на
прокси не нужна.

## Что нужно

- Linux x86_64 с glibc 2.39 или новее: Debian 13, Ubuntu 24.04 и новее. Либо Docker.
- Пакеты `libdbus-1-3` и `ca-certificates`.
- Около 1 ГБ на диске под модели. При первом запуске программа скачивает их
  (~520 МБ с HuggingFace) и ONNX Runtime (~10 МБ с GitHub).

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

`likes-server check` показывает, какие адреса и папки программа возьмёт.

## Пароль и токены

```bash
likes-server password                    # спросит пароль в терминале
printf '%s\n' "$PASS" | likes-server password   # или прочитает строку из stdin
likes-server token create backup --read-only     # токен покажется один раз
likes-server token list
likes-server token revoke 1a2b3c4d
```

Без пароля `likes-server serve` не запустится. Команды меняют `secrets.bin`, и
запущенный сервер сразу это видит. Новый пароль завершает все сессии в браузерах.

Команды должны работать с теми же переменными окружения, что и сервер (папка
данных и файл ключа).

## systemd

```bash
sudo useradd --system --home-dir /var/lib/likes-sync --shell /usr/sbin/nologin likes-sync
sudo mkdir -p /opt/likes-sync-server /etc/likes-sync
sudo tar -xzf LikesSync-Server-*-linux-x64.tar.gz -C /opt/likes-sync-server --strip-components=1
sudo cp /opt/likes-sync-server/likes-server.service /etc/systemd/system/
sudo cp /opt/likes-sync-server/server.env.example /etc/likes-sync/server.env
sudoedit /etc/likes-sync/server.env              # LIKES_SYNC_PUBLIC_URL
sudo systemctl daemon-reload

# пароль: от имени пользователя службы, с её папками
sudo systemd-run --pty --uid=likes-sync -p StateDirectory=likes-sync \
  -E LIKES_SYNC_DATA_DIR=/var/lib/likes-sync/data \
  -E LIKES_SYNC_SECRET_KEY_FILE=/var/lib/likes-sync/secret.key \
  /opt/likes-sync-server/likes-server password

sudo systemctl enable --now likes-server
journalctl -u likes-server -f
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
папку для картинок, дайте этому пользователю права на запись в неё.

Токены в Docker: `docker compose … exec likes-sync likes-server token create cron`.

## Прокси

Примеры: `nginx.conf` и `Caddyfile` (в архиве сервера лежат рядом с программой,
в репозитории — в `packaging/server`). Прокси должен:

- передавать имя сервера (`Host`);
- передавать `X-Forwarded-For` и `X-Forwarded-Proto`;
- не буферизовать `/api/v1/events`: в nginx `proxy_buffering off`, хотя программа
  и так отвечает `X-Accel-Buffering: no`.

Basic auth на прокси не нужен: всё, кроме `/healthz` и страницы входа, требует
пароль или токен.

## Вход в Reddit и X

На сервере нет окна, где можно войти в аккаунт. Поэтому вход выполняется через cookie
из браузера, где вы уже вошли:

1. Откройте reddit.com или x.com в браузере на своём компьютере и войдите.
2. Откройте инструменты разработчика (F12) → «Приложение» (Application) → Cookies.
3. Скопируйте значения:
   - Reddit: `reddit_session`;
   - X: `auth_token` и `ct0`.
4. Вставьте их в веб-интерфейсе: «Аккаунты» → сервис → «Вход с cookie из браузера».
   Или отправьте программе сами:

```bash
curl -X PUT https://likes.example.com/api/v1/accounts/x/cookies \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"cookies": {"auth_token": "…", "ct0": "…"}}'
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
- **OAuth** на сервере не работает: для него нужен браузер на той же машине.
