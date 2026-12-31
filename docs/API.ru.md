# Likes Sync: веб-API

[English](API.md) · **Русский**

Все возможности программы доступны по HTTP: состояние, синхронизация, источники,
библиотека, файлы, настройки, токены и поток событий. API работает в двух местах:

- **режим сервера** (`likes-sync server`, см. [SERVER.ru.md](SERVER.ru.md)): всегда включён;
- **программа на компьютере**: когда в настройках включён «Веб-сервер». Слушает
  127.0.0.1, а с «Доступом из домашней сети» — и другие устройства. Возможности
  везде одинаковые.

Окно программы и API работают через один и тот же обработчик, поэтому возможности
у них одинаковые. Адреса начинаются с `/api/v1`. Ответы в JSON, время в UTC (RFC 3339).

Машиночитаемое описание всех адресов и схем: [openapi.yaml](openapi.yaml) (OpenAPI 3.1).

## Вход

Два способа:

| Способ | Для чего | Как |
|---|---|---|
| Сессия | браузер | `POST /api/v1/auth/login` с паролем; ответ ставит cookie `ls_session` (HttpOnly, SameSite=Strict, Secure при HTTPS) на 30 дней, вход сохраняется и после перезапуска программы |
| Токен | скрипты и программы | заголовок `Authorization: Bearer lsk_…` |

- Токен создают после входа по паролю (`POST /api/v1/tokens`) или на сервере командой
  `likes-sync server token create`. Токен показывается **один раз**, программа хранит только его хэш.
- Токен «только для чтения» может читать всё и искать (`POST /api/v1/search`), но
  не может ничего менять.
- Токены не могут менять пароль, управлять токенами и плагинами и указывать библиотеке другую
  папку — для этого нужна сессия.
- Новый пароль завершает все сессии. Токены продолжают работать, пока их не отзовут.
- После 5 неверных паролей с одного адреса вход для него закрывается на минуту:
  ответ 429 с заголовком `Retry-After` (сколько секунд ждать).
  За прокси адрес берётся из `X-Forwarded-For`, но только от доверенных прокси.

**Защита от CSRF.** Если запрос, который что-то меняет, пришёл с cookie сессии и
у него есть заголовок `Origin`, этот адрес должен совпадать с адресом программы.
Иначе ответ 403. Запросы с токеном не проверяются: браузер не подставляет токен сам.

**Имя сервера.** Принимаются только запросы к `127.0.0.1`/`localhost`, к IP-адресам
(когда программа слушает сеть) и к имени из `LIKES_SYNC_PUBLIC_URL`. На другие имена
ответ 421: это защита от DNS rebinding.

## Ошибки

| Код | Значение |
|---|---|
| 200, 201 | данные в теле |
| 204 | выполнено, тела нет |
| 400 | неверный запрос или операция не удалась: `{"error": "текст"}` |
| 401 | нужен вход (нет сессии или неверный токен) |
| 403 | нельзя: токен только для чтения, нужна сессия, чужой Origin, неверный текущий пароль |
| 404 | нет такого файла или адреса API |
| 421 | неизвестное имя сервера |
| 429 | слишком много неверных паролей |

Тексты ошибок рассчитаны на показ людям. Они на языке, выбранном в настройках (`language`:
`ru` или `en`). Если там `system`, язык определяет заголовок `Accept-Language` запроса, а без
него — язык компьютера.

## Адреса

### Вход и токены

| Метод и адрес | Тело | Ответ |
|---|---|---|
| `POST /api/v1/auth/login` | `{"password": "…"}` | 204 и cookie |
| `POST /api/v1/auth/logout` | — | 204 |
| `GET /api/v1/auth/session` | — | `{"kind": "session"}` или `{"kind": "token", "token_id": "…", "read_only": true}` |
| `POST /api/v1/auth/password` (сессия) | `{"current": "…", "new": "…"}` | 204; после этого нужно войти заново |
| `GET /api/v1/tokens` (сессия) | — | `[ApiTokenInfo]` |
| `POST /api/v1/tokens` (сессия) | `{"name": "backup", "read_only": true}` | 201 `{"token": "lsk_…", "info": ApiTokenInfo}` |
| `DELETE /api/v1/tokens/{id}` (сессия) | — | 204 |

`ApiTokenInfo`: `id`, `name`, `read_only`, `created`, `last_used`. `last_used` хранится
только с момента запуска программы.

### Состояние и события

| Метод и адрес | Ответ |
|---|---|
| `GET /healthz` (без входа) | `ok` |
| `GET /api/v1/info` | `{"version", "mode": "server"\|"desktop", "os": "windows"\|"linux"\|…, "folders"}` |
| `GET /api/v1/plugins` | [плагины](PLUGINS.ru.md): `{"plugins": [{"name", "id", "title", "version", "hosts", "state": {"is": "on", "off", "other_version" или "broken", "reason"}, "described"}], "removed": [{"id", "title", "hidden"}]}` |
| `GET /api/v1/status` | `DaemonStatus`: фаза синхронизации, прогресс, последняя и следующая синхронизация, классификатор, веб |
| `GET /api/v1/events` | поток Server-Sent Events, см. ниже |
| `GET /api/v1/stats` | статистика хранилища |
| `GET /api/v1/runs?limit=20` | последние синхронизации |

### Плагины

Для всех этих запросов нужна сессия. `{name}` — это `name` из `GET /api/v1/plugins`.

| Метод и адрес | Тело | Ответ |
|---|---|---|
| `POST /api/v1/plugins/check` | файл `.zip` до 32 МБ | `{"good": {"described": {"manifest", "logo"}, "installed": [версия, домены] или null}}` или `{"bad": "что не так"}`; ничего не устанавливается |
| `POST /api/v1/plugins` | файл `.zip` | 204, плагин установлен или заменил плагин с тем же id |
| `PATCH /api/v1/plugins/{name}` | `{"enabled": false}` | 204, отключён или включён |
| `DELETE /api/v1/plugins/{name}` | — | 204, удалён вместе со входом и настройками сервиса; файлы остаются |
| `POST /api/v1/plugins/removed/{platform}/hide` | — | 204, не показывать сервис, оставшийся без плагина |

Идущая синхронизация на время изменения останавливается, потом запускается снова.

### Синхронизация и библиотека

| Метод и адрес | Тело | Ответ |
|---|---|---|
| `POST /api/v1/sync` | пусто или `{"platform": "reddit"\|"x"\|"tumblr"\|"bluesky"\|"pixiv"}` | 204, синхронизация запущена |
| `POST /api/v1/sync/cancel` | — | 204, остановить синхронизацию; нескачанное остаётся в очереди. Если ничего не запущено, тоже 204 |
| `POST /api/v1/media/retry-failed` | — | 204, повторить неудачные загрузки |
| `POST /api/v1/components/download` | `{"component":"siglip"}` или `{}` | 204, скачать один компонент (`siglip`, `siglip_text`, `tagger`, `ocr`, `runtime`, `direct_ml`, `tensor_rt`, `pixai`) или все недостающие для текущих настроек. `folders`, классификатор папок, поставляется с программой: если он есть в `required`, но не в `installed`, его файл потерян и картинки не сортируются. Состояние доступно в `components` ответа `/api/v1/status` и событий `status` |
| `POST /api/v1/library/reclassify` | — | 204, заново разобрать и разложить все файлы |
| `GET /api/v1/updates/notes` | — | что нового в версиях после этой: `[{"version", "published", "text"}]`, текст в Markdown. Какая версия вышла, видно в `updates` ответа `/api/v1/status` |
| `POST /api/v1/updates/check` | — | 204, проверить новую версию сейчас |
| `POST /api/v1/updates/install` (сессия) | — | 204, скачать новую версию и перезапуститься с ней, когда закончится другая работа; действует, если `updates.way` в состоянии равно `install` |
| `POST /api/v1/updates/cancel` (сессия) | — | 204, остановить обновление, пока программа не начала перезапуск |
| `POST /api/v1/updates/hide` | — | 204, убрать сообщение о новой версии |
| `POST /api/v1/library/folders/move` (сессия) | `{"old": "C:\\Old", "new": "D:\\New"}` | 204, файлы папки `old` (см. `folders` в `/api/v1/stats`) теперь в `new`. Сами файлы не перемещаются; 400, если их там нет |
| `POST /api/v1/library/folders/plan` (сессия) | `{"platform": "pixiv", "path": "D:\\Pixiv"}` | `{"path", "files", "bytes", "copies", "free"}`: что перенесёт такая папка. Без `platform` — общая папка, без `path` — возврат в общую |
| `POST /api/v1/library/folders/set` (сессия) | то же и `"move_files": true` | 204, новые файлы сохраняются туда, прежние переносятся, если попросить. Состояние в `moving` ответа `/api/v1/status` |
| `POST /api/v1/library/files/move` (сессия) | `{"platform": "pixiv"}` или `{}` | 204, перенести файлы, которые лежат не в папке своего сервиса (`misplaced` в `/api/v1/stats`) |
| `POST /api/v1/library/files/move/cancel` | — | 204, остановить перенос после текущего файла |
| `GET /api/v1/local/folders` | — | `[{"id", "path", "files", "bytes", "skipped", "present", "checked_at"}]`: локальные папки пользователя. Файлы в них только читаются |
| `POST /api/v1/local/folders/plan` (сессия) | `{"path": "D:\\Pictures"}` | `{"path", "parts": [{"key", "files", "bytes"}]}`: подпапки с картинками; `.` — файлы в самой папке. Ничего не меняет |
| `POST /api/v1/local/folders` (сессия) | `{"path": "D:\\Pictures", "skipped": ["Drafts"]}` | 204, добавить картинки папки без указанных подпапок. Ход виден в `adding` ответа `/api/v1/status` |
| `PUT /api/v1/local/folders/{id}/skipped` (сессия) | `{"skipped": []}` | 204, не брать другие подпапки |
| `PUT /api/v1/local/folders/{id}/path` (сессия) | `{"path": "E:\\Pictures"}` | 204, папка теперь в другом месте; 400, если её файлов там нет |
| `DELETE /api/v1/local/folders/{id}` (сессия) | — | 204, убрать папку из библиотеки. Файлы на диске остаются |
| `POST /api/v1/library/reclassify/cancel` | — | 204, остановить разбор после текущего файла. Перекладка файлов после смены настроек не прерывается |
| `POST /api/v1/search` | `MediaQuery` | `{"total", "items": [MediaRecord]}` |
| `GET /api/v1/tags?kind=character&limit=100` | — | `[{"kind", "name", "files"}]`; `kind`: `character`, `fandom`, `general` или нет |
| `GET /api/v1/media/recent?limit=50` | — | `[MediaRecord]` |
| `GET /api/v1/media/{id}` | — | `MediaRecord` |
| `GET /api/v1/media/{id}/preview/{size}` | — | картинка-превью |
| `GET /api/v1/media/{id}/file` | — | исходный файл |
| `POST /api/v1/media/{id}/show` | — | `MediaRecord`; показывать в библиотеке эту копию картинки |
| `POST /api/v1/media/{id}/separate` | — | 204, показывать копии картинки отдельными карточками; больше они не объединяются |

Копии одной картинки (в том числе из разных сервисов) поиск отдаёт одной записью. Все её
посты перечислены в `copies`; запись находится по тегам, папке и сервису любой копии.

`MediaQuery`:

```json
{
  "tags": [{"kind": "character", "name": "alice"}],
  "text": ["down the rabbit hole"],
  "folder": "art",
  "platforms": ["reddit", "x"],
  "oldest_first": false,
  "limit": 60,
  "offset": 0
}
```

Порядок — как в лентах сервисов: сверху самые новые лайки, а не последние скачанные
файлы; `oldest_first` переворачивает его. Все теги должны совпасть, все фразы из `text` — найтись в
тексте на картинке (в длинных прощаются одна-две неверные буквы). Прочитанный текст — в `MediaRecord.text`.
`folder` и `platforms` необязательны: пустой `platforms` означает все сервисы. Старые клиенты
могут передавать один сервис в `platform`. `limit` от 1 до 200.

С `similar_to` (id файла) поиск идёт только среди похожих на него картинок: сначала самые
близкие, не больше 100. Остальные фильтры действуют среди них, а `by_date` или `oldest_first`
расставляет их как в библиотеке. Почти одинаковые варианты одной картинки приходят одной
записью, остальные лежат в её `variants`. В ответе тогда есть и `similar`: теги и сервисы всех
этих картинок с числом файлов. Нужен полный набор функций ИИ.

С `description` (`"кот спит на подоконнике"`) поиск идёт среди картинок, подходящих под эти
слова. Слабые совпадения отбрасываются, так что может не найтись ничего; порядок, фильтры и `similar` работают так же. В `suggested` приходят до трёх тегов
библиотеки с тем же смыслом. Кроме полного набора функций ИИ нужен компонент `siglip_text`:
`POST /api/v1/components/download` с `{"component":"siglip_text"}`. Если задан `similar_to`,
`description` не учитывается.

В `MediaRecord.path` только имя файла: где файл лежит на диске, API не сообщает.

### Источники

| Метод и адрес | Тело | Ответ |
|---|---|---|
| `GET /api/v1/sources` | — | `[{"platform", "mode", "connected", "username", "last_error", "signed_in"}]` |
| `PUT /api/v1/sources/{platform}/cookies` | `{"cookies": {"name": "value"}}` или `{"cookie_header": "a=1; b=2"}` | 204 после проверки у сервиса |
| `POST /api/v1/sources/{platform}/login` | пусто, `{"expected_mode":"cookie"}` или ссылка Reddit в поле `link` | 204, открывает окно на ПК с Likes Sync. Несовпадение `expected_mode` и выбранного способа прерывает вход |
| `PUT /api/v1/sources/bluesky/app-password` | `{"identifier": "name.bsky.social", "password": "xxxx-xxxx-xxxx-xxxx"}` | 204 после проверки у сервиса |
| `POST /api/v1/sources/tumblr/oauth/start` | `{"client_id":"…"}` | 200, `{"url":"…"}` для открытия в браузере |
| `POST /api/v1/sources/tumblr/oauth/finish` | `{"callback_url":"…","client_secret":"…"}` | 204, подключение Tumblr завершено |
| `DELETE /api/v1/sources/{platform}` | — | 204, выход |

`platform`: `reddit`, `x`, `tumblr`, `bluesky` или `pixiv`. Для Pixiv доступны ленты `pixiv_bookmarks` и `pixiv_private_bookmarks` (открытые и скрытые закладки); вход только через сайт, нужна cookie `PHPSESSID` вошедшего аккаунта. Для Bluesky доступны ленты `bluesky_likes` и `bluesky_bookmarks`; нужен пароль приложения, основной пароль аккаунта программа не принимает. Пароль не сохраняется, хранятся только токены сессии. Для Tumblr доступна лента `tumblr_likes`. Для входа на сервере используйте два запроса из одной сессии с паролем. Через 10 минут или при получении новой ссылки предыдущая попытка истекает. Передавайте адрес и секрет только в теле запроса по защищённому соединению. `mode`: `cookie` (вход через сайт) или `o_auth` (официальный API). `signed_in` — способы, вход по которым сохранён. Если вход другим способом не удался, снова выбирается тот, который работает.

Вставка cookie работает в режиме «Вход через сайт» (`mode: "cookie"` в настройках
сервиса). Нужные cookie:

- **Reddit:** `reddit_session`;
- **X:** `auth_token`, `ct0` и `twid`;
- **Pixiv:** `PHPSESSID` вошедшего аккаунта.

Перед сохранением программа спрашивает у сервиса имя пользователя. Если сервис
отверг cookie, ответ 400 и ничего не сохраняется.
Значения cookie не попадают в журнал. Как их скопировать, написано в [SERVER.ru.md](SERVER.ru.md#вход-в-reddit-x-и-pixiv).

### Настройки

| Метод и адрес | Тело | Ответ |
|---|---|---|
| `GET /api/v1/settings` | — | `Settings` |
| `PUT /api/v1/settings` | `Settings` целиком | 204 |
| `PATCH /api/v1/settings` | JSON Merge Patch (RFC 7396) | 204 |

Через API нельзя менять `web` (доступ через браузер) и `autostart`: эти поля остаются
как были. На сервере их задают переменные окружения, на компьютере — окно программы.

```bash
curl -X PATCH https://likes.example.com/api/v1/settings \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"sync_interval_minutes": 120, "x": {"download_nsfw": false}}'
```

`classifier.ai` задаёт ИИ-функции: `none` (картинки только скачиваются), `basic`
(SigLIP раскладывает их по папкам) или `full` (ещё персонажи, фэндомы, теги и текст на
картинках). При переходе на больший вариант недостающие компоненты скачиваются сами.

`onboarding: true` — новая установка, первые шаги ещё не пройдены: компоненты не
скачиваются и расписание не работает. Без веб-интерфейса их можно завершить так:

```bash
curl -X PATCH https://likes.example.com/api/v1/settings \
  -H "Authorization: Bearer $TOKEN" -H "Content-Type: application/json" \
  -d '{"onboarding": false, "classifier": {"ai": "basic"}}'
```

## Поток событий

`GET /api/v1/events` отдаёт `text/event-stream`. Первое событие — текущий `status`,
дальше события приходят по мере появления:

| `event:` | `data:` |
|---|---|
| `status` | `DaemonStatus` |
| `media_saved` | `MediaRecord` |
| `sync_finished` | `SyncRun` |
| `sources_changed` | `null` |
| `plugins_changed` | `null` |
| `settings_changed` | `null` |
| `log` | `{"level": "info"\|"warn"\|"error", "message"}` |
| `quitting` | `null`: программу закрыли (значок в трее или `Shutdown`), поток сейчас закроется |

Поток закрывается при выходе, смене пароля или отзыве токена. Каждые 15 секунд
приходит комментарий, чтобы соединение не закрылось. В браузере удобно использовать
`new EventSource("/api/v1/events")`. Ответ содержит `X-Accel-Buffering: no`, чтобы
nginx не буферизовал поток.

## Примеры

```bash
# вход по паролю и токен для скриптов
curl -c jar -H "Content-Type: application/json" -d '{"password":"…"}' https://likes.example.com/api/v1/auth/login
curl -b jar -H "Content-Type: application/json" -d '{"name":"cron"}' https://likes.example.com/api/v1/tokens

TOKEN=lsk_…
H="Authorization: Bearer $TOKEN"
curl -H "$H" https://likes.example.com/api/v1/status
curl -H "$H" -X POST https://likes.example.com/api/v1/sync
curl -H "$H" -H "Content-Type: application/json" \
  -d '{"tags":[{"kind":"fandom","name":"alice in wonderland"}],"limit":20}' \
  https://likes.example.com/api/v1/search
curl -H "$H" -o picture.jpg https://likes.example.com/api/v1/media/42/file
curl -N -H "$H" https://likes.example.com/api/v1/events

# вход в X по cookie из браузера
curl -H "$H" -X PUT -H "Content-Type: application/json" \
  -d '{"cookie_header":"auth_token=…; ct0=…; twid=…"}' \
  https://likes.example.com/api/v1/sources/x/cookies
```
