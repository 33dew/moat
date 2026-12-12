# Webhooks

```sh
moat config webhook_url https://panel.example.com/moat/webhook
systemctl restart moat
```

Moat POSTs every event as JSON:

```http
POST /moat/webhook
Content-Type: application/json
X-Moat-Event: server.crashed
X-Moat-Signature: sha256=5d2c…

{"type": "server.crashed", "server": "mc1", "at": 1797062628, "data": {"exit_code": 1, "crashes": 3, "gave_up": false, "restart_in": 8}}
```

Failed deliveries are retried 3 times. Answer with any `2xx` quickly and do slow work in the background.

## Events

| Type | Data |
| --- | --- |
| `server.created`, `server.deleted` | |
| `server.updated` | `notes`: changes that apply on the next start |
| `server.status` | `status`, `exit_code` when it stopped |
| `server.crashed` | `exit_code`, `crashes`, `gave_up`, `restart_in` |
| `server.oom` | |
| `server.error` | `error`, sometimes `action` |
| `install.started`, `install.finished`, `install.failed` | `error` on failure |
| `site.certificate_issued`, `site.certificate_failed`, `site.certificate_installed` | `domain`, `error` |
| `backup.started`, `backup.completed`, `backup.failed`, `backup.deleted` | `backup`, `size`, `sha256`, `error`, `reason` |
| `restore.started`, `restore.completed`, `restore.failed` | `backup`, `restored`, `error` |

## Verifying the signature

The signature is `sha256=` followed by the hex HMAC-SHA256 of the raw request body, keyed with the node token. Compute it over the bytes you received, before parsing JSON, and compare in constant time.

::: code-group

```ts [Express]
import { verifyWebhook } from "@moat/sdk";

app.post("/moat/webhook", express.raw({ type: "*/*" }), async (req, res) => {
  const event = await verifyWebhook(req.body, req.get("x-moat-signature"), process.env.MOAT_TOKEN);
  if (!event) return res.status(401).end();
  queue.push(event);
  res.status(204).end();
});
```

```python [Flask]
import hashlib, hmac, json

@app.post("/moat/webhook")
def webhook():
    body = request.get_data()
    expected = "sha256=" + hmac.new(MOAT_TOKEN.encode(), body, hashlib.sha256).hexdigest()
    if not hmac.compare_digest(expected, request.headers.get("X-Moat-Signature", "")):
        abort(401)
    queue.put(json.loads(body))
    return "", 204
```

```php [PHP]
$body = file_get_contents('php://input');
$expected = 'sha256=' . hash_hmac('sha256', $body, getenv('MOAT_TOKEN'));
if (!hash_equals($expected, $_SERVER['HTTP_X_MOAT_SIGNATURE'] ?? '')) {
    http_response_code(401);
    exit;
}
$event = json_decode($body, true);
```

:::

The same events also arrive on each server's [WebSocket](/panel/console).
