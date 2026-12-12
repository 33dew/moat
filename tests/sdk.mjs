import http from 'node:http';
import fs from 'node:fs';
import { Moat, MoatError, verifyWebhook } from '/sdk/index.js';

const TOKEN = process.env.MOAT_TOKEN;
const moat = new Moat({ url: process.env.MOAT_URL ?? 'http://127.0.0.1:8080', token: TOKEN });
const ID = 't-sdk';
const results = [];
const hooks = [];
const ok = (name, detail) => { results.push('PASS'); console.log(`  PASS  ${name}: ${detail}`); };
const bad = (name, detail) => { results.push('FAIL'); console.log(`  FAIL  ${name}: ${detail}`); };
const check = (cond, name, pass, fail) => (cond ? ok(name, pass) : bad(name, fail ?? pass));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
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
  req.on('end', async () => {
    const good = await verifyWebhook(body, req.headers['x-moat-signature'], TOKEN);
    const forged = await verifyWebhook(body, req.headers['x-moat-signature'], 'wrong');
    hooks.push({ ok: !!good && !forged, event: good });
    res.end('ok');
  });
});
await new Promise((r) => hookServer.listen(9099, '127.0.0.1', r));

console.log('== moat SDK tests');
await moat.delete(ID).catch(() => {});

{
  const sys = await moat.system();
  let err = null;
  try { await new Moat({ url: moat.url, token: 'nope' }).system(); } catch (e) { err = e; }
  check(sys.cpus > 0 && err instanceof MoatError && err.status === 401, 'system-and-errors', `${sys.cpus} cpus, bad token -> MoatError ${err?.status}`);
}

{
  const created = await moat.create({
    id: ID, image: 'node:22-alpine', cmd: ['node', 'server.js'],
    limits: { memory: '128M', disk: '64M', pids: 64 },
    install: { image: 'alpine:3.20', script: fs.readFileSync('/tests/payloads/install.sh', 'utf8') },
    stop: { command: 'stop', timeout: 10 },
    start: true,
  });
  const up = await until(async () => (await moat.get(ID)).status === 'running');
  check(created.id === ID && up, 'create-and-start', `created, running after install`);
}

{
  const t = await moat.issueToken(ID, { scopes: ['console', 'command'], ttl: 60 });
  const output = [];
  let status = null;
  let errorMsg = null;
  const con = moat.console(ID, {
    output: (c) => output.push(c),
    status: (s) => (status = s),
    error: (m) => (errorMsg = m),
  }, t.token);
  await new Promise((r) => con.socket.addEventListener('open', r));
  await sleep(500);
  con.send('ping');
  const pong = await until(async () => output.join('').includes('pong'), 10000);
  con.power('restart');
  const denied = await until(async () => errorMsg, 5000);
  con.close();
  check(pong && status === 'running' && denied, 'console', `status ${status}, ping -> pong, power denied without scope ("${errorMsg}")`, `pong=${pong} status=${status} err=${errorMsg}`);
}

{
  const s = await moat.stats(ID);
  const lines = await moat.logs(ID, 20);
  check(s.memory > 0 && s.memory_limit === 128 * 1024 * 1024 && lines.length > 0, 'stats-and-logs', `memory ${s.memory} / ${s.memory_limit}, ${lines.length} log lines`);
}

{
  const up = await moat.upload(ID, '/cfg/app.json', JSON.stringify({ a: 1 }));
  const list = await moat.listFiles(ID, '/cfg');
  const text = await moat.readFile(ID, '/cfg/app.json');
  const z = await moat.compress(ID, ['/cfg'], '/cfg.zip');
  await moat.deleteFiles(ID, ['/cfg']);
  const x = await moat.decompress(ID, '/cfg.zip');
  const back = await moat.readFile(ID, '/cfg/app.json');
  let denied = null;
  const ro = await moat.issueToken(ID, { scopes: ['files.read'], ttl: 60 });
  try { await new Moat({ url: moat.url, token: ro.token }).upload(ID, '/x.txt', 'x'); } catch (e) { denied = e.status; }
  const viaLink = await (await fetch(moat.downloadUrl(ID, '/cfg/app.json', ro.token))).text();
  check(up.size === 7 && list[0]?.name === 'app.json' && text === '{"a":1}' && z.files === 2 && x.extracted === 1 && back === text && denied === 403 && viaLink === text, 'files', `upload, list, read, zip, delete, unzip round-trip; read-only token upload -> ${denied}; download link works`, `${JSON.stringify({ up, list, text, z, x, back, denied, viaLink })}`);
}

{
  const u = await moat.update(ID, { limits: { cpu: 0.5 } });
  const st = await moat.stop(ID);
  check(u.limits.cpu === 0.5 && st.status === 'offline', 'update-and-stop', `cpu ${u.limits.cpu}, status after stop ${st.status}`);
}

{
  const b = await moat.createBackup(ID, { name: 'sdk', ignore: ['*.zip'], wait: true });
  await moat.deleteFiles(ID, ['/cfg']);
  const r = await moat.restoreBackup(ID, b.id, { wait: true });
  const back = await moat.readFile(ID, '/cfg/app.json');
  const locked = await moat.updateBackup(ID, b.id, { locked: true });
  let refused = null;
  try { await moat.deleteBackup(ID, b.id); } catch (e) { refused = e.status; }
  const bytes = (await (await moat.downloadBackup(ID, b.id)).arrayBuffer()).byteLength;
  await moat.deleteBackup(ID, b.id, { force: true });
  const list = await moat.backups(ID);
  const h = await moat.history(ID, '1h');
  check(b.status === 'ok' && r.restored > 0 && back === '{"a":1}' && locked.locked && refused === 409 && bytes === b.size && list.backups.length === 0 && h.interval === 10, 'backups-and-history', `backup ${b.size} B, restored ${r.restored} entries, locked delete -> ${refused}, download ${bytes} B, history ${h.points.length} points`, JSON.stringify({ b, r, back, refused, bytes, list, h: h.interval }));
}

{
  await moat.delete(ID);
  let gone = null;
  try { await moat.get(ID); } catch (e) { gone = e.status; }
  await sleep(1500);
  const mine = hooks.filter((h) => h.event?.server === ID || !h.event);
  const allOk = mine.length > 0 && mine.every((h) => h.ok);
  check(gone === 404 && allOk, 'delete-and-webhooks', `get after delete -> ${gone}; ${mine.length} webhooks verified by verifyWebhook, forged key rejected`, `gone=${gone} hooks=${JSON.stringify(mine.map((h) => h.ok))}`);
}

hookServer.close();
const failed = results.filter((r) => r === 'FAIL').length;
console.log(`== summary: ${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
