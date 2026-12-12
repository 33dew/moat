# Tokens and scopes

## Node token

One per node, 64 hex characters, in `/var/lib/moat/config.json`. Your panel sends it as `Authorization: Bearer <token>`. It can do everything, including minting server tokens.

```sh
moat token            # show
moat token --rotate   # replace; invalidates every server token
```

## Server tokens

Short-lived tokens for one server and a set of scopes, for players' browsers:

```http
POST /api/servers/mc1/tokens
Authorization: Bearer <node token>

{ "scopes": ["console", "command", "stats"], "ttl": 900 }
```

```json
{ "token": "eyJhbGciOiJIUzI1NiIs…", "expires_at": 1797063510, "scopes": ["console", "command", "stats"] }
```

| Scope | Allows |
| --- | --- |
| `console` | Open the WebSocket, read console output and status |
| `command` | Send console commands over the WebSocket |
| `power` | Start, stop, restart, kill over the WebSocket |
| `stats` | `stats` frames, `/stats` and `/stats/history` |
| `files` | Read and write files, SFTP read-write |
| `files.read` | Read files and download, SFTP read-only |
| `backups` | List, create, download, restore and delete backups |

`ttl` is 10 to 86400 seconds (default 900). Send the token as a bearer header, or as `?token=` where headers are impossible (WebSockets, download links).

## Signing tokens yourself

Server tokens are HS256 JWTs signed with the node token, so your panel can mint them without a request to the node:

```json
{ "sub": "mc1", "scopes": ["console", "stats"], "iat": 1797062610, "exp": 1797063510 }
```

::: code-group

```ts [Node.js]
import crypto from "node:crypto";

function serverToken(nodeToken: string, server: string, scopes: string[], ttl = 900) {
  const b64 = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const input = `${b64({ alg: "HS256", typ: "JWT" })}.${b64({ sub: server, scopes, iat: now, exp: now + ttl })}`;
  return `${input}.${crypto.createHmac("sha256", nodeToken).update(input).digest("base64url")}`;
}
```

```python [Python]
import base64, hashlib, hmac, json, time

def server_token(node_token: str, server: str, scopes: list[str], ttl: int = 900) -> str:
    b64 = lambda v: base64.urlsafe_b64encode(json.dumps(v).encode()).rstrip(b"=").decode()
    now = int(time.time())
    signing_input = f'{b64({"alg": "HS256", "typ": "JWT"})}.{b64({"sub": server, "scopes": scopes, "iat": now, "exp": now + ttl})}'
    sig = hmac.new(node_token.encode(), signing_input.encode(), hashlib.sha256).digest()
    return signing_input + "." + base64.urlsafe_b64encode(sig).rstrip(b"=").decode()
```

```php [PHP]
function serverToken(string $nodeToken, string $server, array $scopes, int $ttl = 900): string
{
    $b64 = fn ($v) => rtrim(strtr(base64_encode(is_string($v) ? $v : json_encode($v)), '+/', '-_'), '=');
    $now = time();
    $input = $b64(['alg' => 'HS256', 'typ' => 'JWT']) . '.' . $b64(['sub' => $server, 'scopes' => $scopes, 'iat' => $now, 'exp' => $now + $ttl]);
    return $input . '.' . $b64(hash_hmac('sha256', $input, $nodeToken, true));
}
```

:::

Tokens cannot be revoked one by one; keep the TTL short and mint a new one when a page loads.
