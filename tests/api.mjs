import http from 'node:http';
import crypto from 'node:crypto';
import fs from 'node:fs';

const URL_BASE = process.env.MOAT_URL ?? 'http://127.0.0.1:8080';
const TOKEN = process.env.MOAT_TOKEN;
const ID = 't-api';
const results = [];
const hooks = [];

const ok = (name, detail) => { results.push(['PASS', name, detail]); console.log(`  PASS  ${name}: ${detail}`); };
const bad = (name, detail) => { results.push(['FAIL', name, detail]); console.log(`  FAIL  ${name}: ${detail}`); };
const check = (cond, name, pass, fail) => (cond ? ok(name, pass) : bad(name, fail ?? pass));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function api(method, path, { body, token = TOKEN } = {}) {
  const r = await fetch(URL_BASE + path, {
    method,
    headers: { ...(token ? { authorization: `Bearer ${token}` } : {}), ...(body ? { 'content-type': 'application/json' } : {}) },
    body: body ? JSON.stringify(body) : undefined,
  });
  const text = await r.text();
  let json = null;
  try { json = text ? JSON.parse(text) : null; } catch { json = text; }
  return { status: r.status, json };
}

async function until(fn, ms = 60000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = await fn();
    if (v) return v;
    await sleep(500);
  }
  return null;
}

const hookServer = http.createServer((req, res) => {
  let body = '';
  req.on('data', (c) => (body += c));
  req.on('end', () => {
    const expected = 'sha256=' + crypto.createHmac('sha256', TOKEN).update(body).digest('hex');
    hooks.push({ ...JSON.parse(body), valid: req.headers['x-moat-signature'] === expected });
    res.end('ok');
  });
});
await new Promise((r) => hookServer.listen(9099, '127.0.0.1', r));
const hookSeen = (type, extra = () => true) => hooks.find((h) => h.server === ID && h.type === type && extra(h));

console.log(`== moat API tests against ${URL_BASE}`);
await api('DELETE', `/api/servers/${ID}`);

{
  const none = await api('GET', '/api/system', { token: null });
  const wrong = await api('GET', '/api/system', { token: 'nope' });
  const good = await api('GET', '/api/system');
  check(none.status === 401 && wrong.status === 401 && good.status === 200 && good.json.cpus > 0, 'auth', `no token 401, wrong token 401, node token 200 (${good.json?.cpus} cpus, backend ${good.json?.backend})`, `${none.status}/${wrong.status}/${good.status}`);
}

{
  const v1 = await api('POST', '/api/servers', { body: { id: '../etc', image: 'alpine:3.20' } });
  const v2 = await api('POST', '/api/servers', { body: { id: 'x', image: 'alpine:3.20', limits: { memory: '1M' } } });
  check(v1.status === 400 && v2.status === 400, 'validation', `bad id and too little memory rejected with 400 (${v2.json?.error})`, `${v1.status}/${v2.status}`);
}

const script = fs.readFileSync('/tests/payloads/install.sh', 'utf8');
const created = await api('POST', '/api/servers', {
  body: {
    id: ID, image: 'node:22-alpine', cmd: ['node', 'server.js'],
    limits: { cpu: 1, memory: '128M', disk: 64 * 1024 * 1024, pids: 64 },
    install: { image: 'alpine:3.20', script },
    stop: { command: 'stop', timeout: 10 },
    start: true,
  },
});
check(created.status === 201 && created.json.status === 'installing', 'create', `201, status '${created.json?.status}', install runs in the background`, `${created.status} ${JSON.stringify(created.json)}`);
{
  const dup = await api('POST', '/api/servers', { body: { id: ID, image: 'alpine:3.20' } });
  check(dup.status === 409, 'duplicate', 'second create with the same id is 409', `${dup.status}`);
}
const running = await until(async () => { const r = await api('GET', `/api/servers/${ID}`); return r.json?.status === 'running' ? r.json : null; });
check(running && running.installed && running.usage?.disk_limit > 0, 'install-then-start', `installed and running (disk ${running?.usage?.disk} / ${running?.usage?.disk_limit} bytes)`, 'server never reached running');

{
  const list = await api('GET', '/api/servers');
  check(list.json?.servers?.some((s) => s.id === ID), 'list', 'server listed');
}

const userTok = (await api('POST', `/api/servers/${ID}/tokens`, { body: { scopes: ['console', 'command'], ttl: 120 } })).json?.token;
{
  const other = await api('GET', '/api/system', { token: userTok });
  const otherServer = await api('POST', `/api/servers/someone-else/power`, { token: userTok, body: { action: 'kill' } });
  const noPower = await api('POST', `/api/servers/${ID}/power`, { token: userTok, body: { action: 'kill' } });
  const tampered = userTok.slice(0, -2) + (userTok.endsWith('AA') ? 'BB' : 'AA');
  const forged = await api('GET', `/api/servers/${ID}/logs`, { token: tampered });
  check(other.status === 403 && otherServer.status === 403 && noPower.status === 403 && forged.status === 401, 'user-token-scope', 'player token cannot reach node endpoints, other servers or power; tampered token 401', `${other.status}/${otherServer.status}/${noPower.status}/${forged.status}`);
}

{
  const ws = new WebSocket(`${URL_BASE.replace('http', 'ws')}/api/servers/${ID}/ws?token=${userTok}`);
  const got = [];
  ws.onmessage = (m) => got.push(JSON.parse(m.data));
  await until(() => ws.readyState === 1, 5000);
  const ready = await until(() => got.some((e) => e.event === 'console' && e.data.includes('ready')), 10000);
  ws.send(JSON.stringify({ event: 'command', data: 'ping' }));
  const pong = await until(() => got.some((e) => e.event === 'console' && e.data.includes('pong')), 10000);
  ws.send(JSON.stringify({ event: 'power', data: 'kill' }));
  const denied = await until(() => got.some((e) => e.event === 'error' && /not allow/.test(e.data)), 5000);
  const status = got.find((e) => e.event === 'status');
  const noStats = !got.some((e) => e.event === 'stats');
  ws.close();
  check(ready && pong && denied && status?.data === 'running' && noStats, 'websocket', `history + status '${status?.data}', 'ping' -> 'pong', power refused, no stats without the scope`, JSON.stringify(got.slice(-5)));
}

{
  const c = await api('POST', `/api/servers/${ID}/command`, { body: { command: 'ping' } });
  const nl = await api('POST', `/api/servers/${ID}/command`, { body: { command: 'ping\nrm -rf /' } });
  await sleep(500);
  const logs = await api('GET', `/api/servers/${ID}/logs?lines=20`);
  check(c.status === 204 && nl.status === 400 && logs.json.lines.filter((l) => l.includes('pong')).length >= 2, 'command-rest', 'REST command delivered, multi-line command rejected', `${c.status}/${nl.status}`);
}

{
  const s = await api('GET', `/api/servers/${ID}/stats`);
  const j = s.json;
  check(s.status === 200 && j.memory > 0 && j.memory_limit === 128 * 1024 * 1024 && j.cpu_limit_percent === 100 && j.pids > 0 && j.disk_limit > 0, 'stats', `memory ${j?.memory}/${j?.memory_limit}, cpu ${j?.cpu_percent}% of ${j?.cpu_limit_percent}%, pids ${j?.pids}/${j?.pids_limit}`, JSON.stringify(j));
}

{
  const p = await api('PATCH', `/api/servers/${ID}`, { body: { limits: { memory: '256M', cpu: 0.5 } } });
  const s = await api('GET', `/api/servers/${ID}/stats`);
  check(p.status === 200 && p.json.limits.memory === 256 * 1024 * 1024 && s.json.memory_limit === 256 * 1024 * 1024 && p.json.status === 'running', 'patch-live', `limits changed while running (${p.json?.notes?.join('; ')})`, JSON.stringify(p.json));
}

{
  const r = await api('POST', `/api/servers/${ID}/reinstall`);
  check(r.status === 409, 'reinstall-running', 'reinstall refused while running (409)', `${r.status}`);
}

{
  const s = await api('POST', `/api/servers/${ID}/power?wait=true`, { body: { action: 'stop' } });
  check(s.status === 200 && s.json.status === 'offline' && s.json.exit_code === 0, 'stop', `graceful stop via stop command, exit ${s.json?.exit_code}`, JSON.stringify(s.json));
}

{
  const r = await api('POST', `/api/servers/${ID}/reinstall?wait=true`);
  const log = await api('GET', `/api/servers/${ID}/install-log`);
  check(r.status === 200 && log.json.log.includes('install finished'), 'reinstall', 'reinstalled while stopped, install log available', `${r.status}`);
}

{
  const a = await api('POST', `/api/servers/${ID}/power`, { body: { action: 'start' } });
  const up = await until(async () => (await api('GET', `/api/servers/${ID}`)).json?.status === 'running', 30000);
  await sleep(1500);
  await api('POST', `/api/servers/${ID}/command`, { body: { command: 'crash' } });
  const crashed = await until(() => hookSeen('server.crashed'), 15000);
  check(a.status === 202 && up && crashed, 'async-power-and-crash', `start accepted (202), crash reported by webhook (restart in ${crashed?.data?.restart_in} s)`, `${a.status} up=${!!up} crashed=${!!crashed}`);
}

{
  const d = await api('DELETE', `/api/servers/${ID}`);
  const g = await api('GET', `/api/servers/${ID}`);
  check(d.status === 204 && g.status === 404, 'delete', 'deleted (204), then 404', `${d.status}/${g.status}`);
}

await sleep(1500);
{
  const types = [...new Set(hooks.filter((h) => h.server === ID).map((h) => h.type))];
  const want = ['server.created', 'install.started', 'install.finished', 'server.status', 'server.updated', 'server.crashed', 'server.deleted'];
  const missing = want.filter((w) => !types.includes(w));
  const unsigned = hooks.filter((h) => !h.valid).length;
  check(missing.length === 0 && unsigned === 0, 'webhooks', `${hooks.length} signed events: ${types.join(', ')}`, `missing ${missing.join(', ')}; ${unsigned} bad signatures`);
}

hookServer.close();
const failed = results.filter((r) => r[0] === 'FAIL').length;
console.log(`\n== summary: ${results.length - failed} passed, ${failed} failed`);
for (const [s, n, d] of results) console.log(`  ${s}  ${n}: ${d}`);
process.exit(failed ? 1 : 0);
