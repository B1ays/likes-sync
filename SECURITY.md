# Security

## Reporting a vulnerability

Please report it privately, not in a public issue:
[open a private report](https://github.com/B1ays/likes-sync/security/advisories/new)
("Security" tab → "Report a vulnerability"). English and Russian are both fine.

Please include:

- the version, the system (Windows or Linux) and the mode: window, web interface or
  server;
- the steps to reproduce it and what an attacker gains.

**Remove your own secrets first:** cookies, tokens, app passwords, Reddit one-time links
and `secrets.bin`. If one of them has already been exposed, sign out of that session or
revoke the token at the service itself.

This is a personal project without a bounty program or guaranteed response times. The fix
and the advisory are published together, and you are credited if you wish.

## Supported versions

Fixes go into the latest release only.

## What matters most

Likes Sync holds sign-ins to other people's services, so these are the serious problems:

- reading cookies, tokens or passwords: from `secrets.bin`, the logs, the API or the
  command line;
- getting into the web interface or the API without the password or a token, or getting
  around the lockout after wrong passwords, or changing something with a read-only token;
- reading or writing files outside the library through the web interface or a downloaded
  post;
- running code through a downloaded picture, a service's reply or a model file.

## Known limits

These are how the program works, not vulnerabilities:

- **Programs running as you can read your secrets.** `secrets.bin` is encrypted with your
  Windows account (DPAPI), or on Linux with a key from the system keyring or a key file.
  That protects a copied file, not a computer that is already compromised.
- **Linux without a system keyring or `LIKES_SYNC_SECRET_KEY_FILE`** (often a server) keeps
  `secrets.bin` unencrypted, readable only by its owner.
- **The web interface speaks plain HTTP.** Put it behind a proxy with HTTPS, as
  [docs/SERVER.md](docs/SERVER.md) (in Russian) describes. Turn on access from the local
  network only in a network you trust.
- **The web password and ordinary API tokens give full access** to the program, including
  managing the connected accounts. Give scripts that only read a read-only token.
