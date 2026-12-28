# Rouster9

An AI gateway written in Rust. Your AI tools (Claude Code, Codex CLI, Hermes and others) talk to one address on your
computer, and Rouster9 sends each request to the provider you choose.

> Rouster9 is based on [9router](https://github.com/decolua/9router) by decolua and contributors (MIT license).
> It is not affiliated with 9router or the Rust Foundation.

## What it does

- **One endpoint for many providers**, with your own API keys and accounts.
- **Combos**: a list of models under one name. When one fails, the next one answers.
- **Format translation** between OpenAI Chat Completions, OpenAI Responses and Claude Messages.
- **Token savers** that shorten tool output before it is sent.
- **Embeddings, images, speech, transcription, web search and web fetch** for the providers that offer them.
- **A dashboard** for accounts, combos, keys and usage.

The server itself runs without Node.js. Node.js is needed to build the dashboard and for one optional token saver
(PXPipe).

## Install

You need macOS or Linux, a current stable Rust, Node.js 24, Python 3 and `sqlite3`.

```bash
npm install                            # React and the UI libraries, for the dashboard build
bash rust/tools/build-dashboard.sh     # builds the dashboard pages
bash rust/tools/server.sh install      # builds the server and installs a copy
bash rust/tools/server.sh start        # starts it on port 20128
```

Open http://127.0.0.1:20128/dashboard. The first password is `123456`: **change it in Settings before you add
accounts.**

Point your tools at `http://127.0.0.1:20128/v1` and use an API key from the dashboard.

## Daily commands

| Command | What it does |
|---|---|
| `bash rust/tools/server.sh status` | shows what runs |
| `bash rust/tools/server.sh start` | backs up the database, then starts or restarts with the newest installed version |
| `bash rust/tools/server.sh back` | goes back to the version before |
| `bash rust/tools/server.sh stop` | stops it |

The server keeps running when you close the terminal. It does not start again by itself after a reboot.

## Files

The names of these folders still come from 9router and will change in a later version.

| Folder | Content |
|---|---|
| `~/9router-rust` | installed versions, database backups and the log |
| `~/9router-rust-test` | the database with your accounts and settings |

The database holds your keys and logins. Never share it, and never let two servers use the same Claude or Codex login:
they sign each other out.

## Reset the dashboard password

This removes the saved password, so `123456` works again. Change it right after you sign in.

```bash
bash rust/tools/server.sh stop
sqlite3 ~/9router-rust-test/db/data.sqlite "UPDATE settings SET data = json_remove(data, '$.password');"
bash rust/tools/server.sh start
```

## Before you use an account login

Some providers do not allow a subscription account in third-party software. Check their terms first. An API key is the
safer choice.

## Development

- `rust/`: the server. Start with `rust/HANDOFF.md`, `rust/MAP.md` and `rust/DECISIONS.md`.
- `ui/`: builds the dashboard from the React files in `src/` and gives them the name Rouster9.
- `src/`, `open-sse/`, `cli/`, `tests/`: the original 9router code. The Rust server is compared with it, so it keeps
  its name and is not edited here.

## License

MIT, see [LICENSE](LICENSE). Copyright (c) 2024-2026 decolua and contributors.
