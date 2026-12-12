# TypeScript SDK

[`sdk/ts`](https://github.com/33dew/moat/tree/main/sdk/ts) is a single file with no dependencies. It works in Node.js 22+, Bun, Deno and browsers.

## Install

The package is not on npm yet. Until it is, use it from the repository:

```sh
git clone https://github.com/33dew/moat
cd moat/sdk/ts && npm install && npm run build
cd /path/to/your/panel && npm install /path/to/moat/sdk/ts
```

or copy [`sdk/ts/src/index.ts`](https://github.com/33dew/moat/blob/main/sdk/ts/src/index.ts) into your project.

## Use

```ts
import { Moat, MoatError, verifyWebhook } from "@moat/sdk";

const moat = new Moat({ url: "https://node1.example.com", token: process.env.MOAT_TOKEN! });

await moat.create({
  id: "bot1",
  image: "node:22-alpine",
  cmd: ["node", "index.js"],
  limits: { cpu: 0.5, memory: "512M", disk: "2G" },
  start: true,
});

try {
  await moat.start("bot1");
} catch (e) {
  if (e instanceof MoatError && e.status === 409) console.log("busy:", e.message);
}
```

| Area | Methods |
| --- | --- |
| Node | `system()` |
| Servers | `list()`, `get(id)`, `create(spec)`, `update(id, patch)`, `delete(id)` |
| Power | `power(id, action, { wait })`, `start(id)`, `stop(id)`, `restart(id)`, `kill(id)`, `command(id, line)`, `reinstall(id)` |
| Output | `logs(id, lines)`, `installLog(id)`, `stats(id)`, `history(id, "1h" \| "24h")` |
| Tokens | `issueToken(id, { scopes, ttl })` |
| Files | `listFiles`, `statFile`, `download`, `readFile`, `downloadUrl`, `upload`, `mkdir`, `rename`, `deleteFiles`, `chmod`, `compress`, `decompress` |
| Websites | `sites(id)`, `setCertificate(id, domain, cert, key)` |
| Backups | `backups`, `createBackup`, `backup`, `updateBackup`, `deleteBackup`, `downloadBackup`, `backupDownloadUrl`, `restoreBackup` |
| Metrics | `prometheus()` |
| Console | `console(id, handlers, token?)`, `consoleUrl(id, token)` |
| Webhooks | `verifyWebhook(body, signature, nodeToken)` |

Errors from the node throw `MoatError` with `status` and the node's `message`.

## In the browser

The same `Console` class runs in the browser with a server token, so you can share code between the panel's server and its frontend:

```ts
import { Moat } from "@moat/sdk";

const { url } = await fetch(`/api/servers/${id}/console`, { method: "POST" }).then((r) => r.json());
const token = new URL(url).searchParams.get("token")!;
const con = new Moat({ url: "https://node1.example.com", token }).console(id, {
  output: (chunk) => term.write(chunk),
});
```

Never ship the node token to a browser.
