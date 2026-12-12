# Building a panel on Moat

Moat does the node side: containers, limits, files, backups, websites. Your panel does everything else: users, plans, billing, deciding which node a server goes to, and who may touch it.

```
            ┌──────────────── your panel ────────────────┐
            │ users · plans · billing · node selection   │
            └──────┬───────────────▲───────────────▲─────┘
     node token    │       webhooks│   SFTP logins │
     (HTTPS API)   ▼               │               │
            ┌──────────────── moat daemon ───────────────┐
            │ containers · quotas · proxy · SFTP · S3    │
            └──────▲─────────────────────────────────────┘
                   │ WebSocket / files with a 15-minute server token
            player's browser
```

## The pieces

| Concern | How Moat handles it | Read |
| --- | --- | --- |
| Talking to a node | HTTPS API with the node token | [API reference](/api/){target="_self"} |
| Letting players use the console and files | Panel mints short-lived server tokens; browsers connect to the node | [Tokens](/panel/tokens), [Console](/panel/console) |
| Knowing what happened | Signed webhooks for every event | [Webhooks](/panel/webhooks) |
| SFTP with your users' passwords | Moat asks your panel | [SFTP logins](/panel/sftp) |
| Code | TypeScript SDK, or any HTTP client | [SDK](/panel/sdk), [Examples](/panel/examples) |

## A typical flow

1. **Order.** A customer buys a plan. Your panel picks a node with room (`GET /api/system` shows allocated memory and disk) and calls `POST /api/servers` with an id you store, the plan's limits and a template's image, command and install script.
2. **Install.** Moat runs the install script and sends `install.finished` to your webhook; with `"start": true` the server starts.
3. **Play.** The customer opens the console page. Your panel checks they own the server and mints a token with `console`, `command`, `power` and `stats`; the browser opens the WebSocket to the node.
4. **Files.** Your file manager page uses a `files` token against the file API, or the customer connects with SFTP using their panel password through the [login callback](/panel/sftp).
5. **Upgrade.** The customer buys more RAM: `PATCH /api/servers/{id}` with new limits, applied live.
6. **Backups.** A nightly job calls `POST .../backups` with `"rotate": true`.
7. **Cancel.** `DELETE /api/servers/{id}` removes the container, data and backups.

## Things your panel must do

- **Authenticate and authorize your users.** Moat trusts whoever holds the node token. Check ownership before minting a server token or calling the API for a user.
- **Keep the node token server-side.** Browsers only ever get server tokens.
- **Choose ids.** Ids are 1–64 letters, digits, `-` and `_`, unique per node. A database id or a short random string works well.
- **Store what you need.** Moat keeps the state of the node, not history beyond 24 hours of metrics.
- **Verify webhook signatures.** Anyone can POST to your webhook URL.

Start from one of the [examples](/panel/examples): the same small panel in Node.js, Python and PHP.
