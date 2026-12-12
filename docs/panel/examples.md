# Examples

[`examples/`](https://github.com/33dew/moat/tree/main/examples) has the same small panel written three times: in **Node.js with Express**, **Python with Flask** and **plain PHP**. They share one frontend in `examples/public`, so the backends contain only what a panel needs to talk to Moat.

Each one:

- lists, creates, starts, stops and deletes servers belonging to a demo user,
- opens a live console in the browser with a server token (the node token never leaves the backend),
- receives webhooks and checks their signatures,
- answers Moat's SFTP login callback (`alice.<server>` / `wonderland`),
- refuses servers that are not the demo user's.

CI runs the same test, [`tests/examples.mjs`](https://github.com/33dew/moat/blob/main/tests/examples.mjs), against all three.

## Run one

You need a Moat node and its token. Start the daemon with the example as its webhook and SFTP callback:

```sh
moat config webhook_url http://127.0.0.1:3000/moat/webhook
moat config sftp_auth_url http://127.0.0.1:3000/moat/sftp
systemctl restart moat
export MOAT_TOKEN=$(moat token)
```

::: code-group

```sh [Node.js]
cd sdk/ts && npm install && npm run build && cd -
cd examples/node-express
npm install
MOAT_URL=http://127.0.0.1:8080 node server.js
```

```sh [Python]
cd examples/python-flask
python -m venv .venv && . .venv/bin/activate
pip install -r requirements.txt
MOAT_URL=http://127.0.0.1:8080 python app.py
```

```sh [PHP]
cd examples/php
MOAT_URL=http://127.0.0.1:8080 php -S 0.0.0.0:3000 index.php
```

:::

Open `http://localhost:3000`. If the panel and your browser are on different machines than the node, set `MOAT_PUBLIC_URL` to the node's address as the browser sees it (for example `https://node1.example.com`); the console connects there.

## The interesting parts

### Creating a server

::: code-group

```js [Node.js]
const server = await moat.create({
  id: PREFIX + name,
  image: 'node:22-alpine',
  cmd: ['node', '-e', APP],
  env: { NAME: name },
  limits: { cpu: 0.5, memory: '128M', disk: '256M', backups: 2 },
  ports: [{ protocol: 'tcp' }],
  stop: { command: 'stop', timeout: 10 },
  start: true,
});
```

```python [Python]
s = moat.create({
    "id": PREFIX + name,
    "image": "node:22-alpine",
    "cmd": ["node", "-e", APP],
    "env": {"NAME": name},
    "limits": {"cpu": 0.5, "memory": "128M", "disk": "256M", "backups": 2},
    "ports": [{"protocol": "tcp"}],
    "stop": {"command": "stop", "timeout": 10},
    "start": True,
})
```

```php [PHP]
$s = $moat->create([
    'id' => PREFIX . $name,
    'image' => 'node:22-alpine',
    'cmd' => ['node', '-e', APP],
    'env' => ['NAME' => $name],
    'limits' => ['cpu' => 0.5, 'memory' => '128M', 'disk' => '256M', 'backups' => 2],
    'ports' => [['protocol' => 'tcp']],
    'stop' => ['command' => 'stop', 'timeout' => 10],
    'start' => true,
]);
```

:::

### Giving the browser a console

::: code-group

```js [Node.js]
const { token } = await moat.issueToken(id, { scopes: ['console', 'command', 'power', 'stats'], ttl: 900 });
res.json({ url: browserMoat.consoleUrl(id, token) });
```

```python [Python]
t = moat.issue_token(server_id, ["console", "command", "power", "stats"])
ws = MOAT_PUBLIC_URL.replace("http", "ws", 1)
return jsonify(url=f"{ws}/api/servers/{quote(server_id)}/ws?token={quote(t['token'])}")
```

```php [PHP]
$t = $moat->issueToken($id, ['console', 'command', 'power', 'stats']);
reply(200, ['url' => Moat::consoleUrl($MOAT_PUBLIC_URL, $id, $t['token'])]);
```

:::

### SFTP login callback

::: code-group

```js [Node.js]
app.post('/moat/sftp', express.raw({ type: '*/*' }), async (req, res) => {
  const login = await verifyWebhook(req.body, req.get('x-moat-signature'), MOAT_TOKEN);
  if (!login) return res.status(401).end();
  const [user, server] = String(login.username).split('.', 2);
  if (!login.password || !USERS[user] || !sameSecret(login.password, USERS[user]) || !owned(server)) return res.status(403).end();
  res.json({ server, scopes: ['files'] });
});
```

```python [Python]
@app.post("/moat/sftp")
def sftp_login():
    login = verify(request.get_data(), request.headers.get("X-Moat-Signature"))
    if login is None:
        abort(401)
    user, _, server = str(login.get("username", "")).partition(".")
    password = login.get("password")
    if not password or user not in USERS or not hmac.compare_digest(password, USERS[user]) or not owned(server):
        abort(403)
    return jsonify(server=server, scopes=["files"])
```

```php [PHP]
$login = Moat::verify(file_get_contents('php://input'), $_SERVER['HTTP_X_MOAT_SIGNATURE'] ?? null, $MOAT_TOKEN);
if ($login === null) {
    reply(401);
}
[$user, $server] = array_pad(explode('.', (string) ($login['username'] ?? ''), 2), 2, '');
$password = $login['password'] ?? null;
if (!is_string($password) || !isset(USERS[$user]) || !hash_equals(USERS[$user], $password) || !owned($server)) {
    reply(403);
}
reply(200, ['server' => $server, 'scopes' => ['files']]);
```

:::

::: warning These are demos
The examples have no login of their own and keep everything in memory. A real panel authenticates its users, stores which servers they own and hashes their passwords.
:::
