# Example panels

The same small hosting panel written three times. All three share the frontend in [`public/`](public) and expose the same routes, so you can compare how each language talks to Moat.

| | Stack | Moat client |
| --- | --- | --- |
| [`node-express`](node-express) | Node.js 22, Express 5 | [`@moat/sdk`](../sdk/ts) |
| [`python-flask`](python-flask) | Python 3.10+, Flask, requests | a 40-line client in `app.py` |
| [`php`](php) | PHP 8.1+ with curl, no framework | [`Moat.php`](php/Moat.php), copy it into Laravel or Symfony |

Each panel:

- lists, creates, starts, stops and deletes the servers of a demo user,
- gives the browser a live console through a 15-minute server token; the node token stays on the backend,
- stores webhooks after checking their signature,
- answers the SFTP login callback: user `alice.<server>`, password `wonderland`,
- answers 404 for servers that are not the demo user's.

## Run

```sh
moat config webhook_url http://127.0.0.1:3000/moat/webhook
moat config sftp_auth_url http://127.0.0.1:3000/moat/sftp
systemctl restart moat
export MOAT_TOKEN=$(moat token) MOAT_URL=http://127.0.0.1:8080
```

```sh
(cd ../sdk/ts && npm install && npm run build)
cd node-express && npm install && node server.js
```

```sh
cd python-flask && pip install -r requirements.txt && python app.py
```

```sh
cd php && php -S 0.0.0.0:3000 index.php
```

Open http://localhost:3000. When the browser reaches the node at another address than the panel does, set `MOAT_PUBLIC_URL` (for example `https://node1.example.com`).

| Variable | Default | |
| --- | --- | --- |
| `MOAT_TOKEN` | required | Node token |
| `MOAT_URL` | `http://127.0.0.1:8080` | Node API as the panel reaches it |
| `MOAT_PUBLIC_URL` | `MOAT_URL` | Node API as browsers reach it |
| `PORT` | `3000` | Panel port (Node.js and Python) |

`tests/examples.mjs` checks all three against a real node; CI runs it on every push.

These are demos: they have no login, keep state in memory and store a plain-text password. A real panel authenticates its users, stores who owns which server and hashes passwords. More in the [documentation](https://33dew.github.io/moat/panel/examples).
