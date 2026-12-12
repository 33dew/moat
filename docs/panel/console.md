# Live console

Browsers connect to the node directly, so console traffic never passes through your panel.

1. The browser asks your panel for a console URL.
2. Your panel checks the user owns the server, mints a token with `console` (and `command`, `power`, `stats` as allowed) and returns `wss://node/api/servers/{id}/ws?token=…`.
3. The browser opens the WebSocket.

## Frames

Every frame is JSON `{"event": …, "data": …}`.

From the node:

| Event | Data |
| --- | --- |
| `console` | A chunk of output. The first frames replay the last 100 lines. |
| `status` | `installing`, `running`, `offline`, … on connect and on every change |
| `stats` | Same object as `GET /stats`, every 2 seconds (needs `stats`) |
| `server.crashed`, `install.finished`, … | Any [event](/panel/webhooks) for this server |
| `error` | A message, e.g. when the token lacks a scope |

From the browser:

```json
{ "event": "command", "data": "say hello" }
{ "event": "power", "data": "restart" }
```

## Browser code

```html
<pre id="out"></pre>
<input id="line"><button id="send">Send</button>
<script>
  const { url } = await (await fetch(`/my-panel/servers/${id}/console`, { method: "POST" })).json();
  const ws = new WebSocket(url);
  ws.onmessage = (m) => {
    const { event, data } = JSON.parse(m.data);
    if (event === "console") out.textContent += data;
    if (event === "status") document.title = data;
  };
  send.onclick = () => ws.send(JSON.stringify({ event: "command", data: line.value }));
</script>
```

Reconnect with a fresh token when the socket closes; tokens expire, the socket does not die when they do, but a new connection needs a valid one.

With the [SDK](/panel/sdk):

```ts
const con = moat.console("mc1", {
  output: (chunk) => term.write(chunk),
  status: (s) => setStatus(s),
  stats: (s) => chart.push(s.cpu_percent, s.memory),
}, token);
con.send("say hi");
con.power("restart");
```

Console output is raw bytes from the server, including ANSI colours; [xterm.js](https://xtermjs.org) renders them.
