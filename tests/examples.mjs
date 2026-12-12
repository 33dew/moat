import { execSync } from 'node:child_process';

const PANEL = process.env.EXAMPLE_URL ?? 'http://127.0.0.1:3000';
const SFTP_PORT = Number(process.env.SFTP_PORT ?? 2022);
const NAME = process.env.EXAMPLE_NAME ?? 'example';
const ID = `demo-ex-${NAME}`;
const results = [];
const ok = (name, detail) => { results.push('PASS'); console.log(`  PASS  ${name}: ${detail}`); };
const bad = (name, detail) => { results.push('FAIL'); console.log(`  FAIL  ${name}: ${detail}`); };
const check = (cond, name, pass, fail) => (cond ? ok(name, pass) : bad(name, fail ?? pass));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function call(method, path, body, headers = {}, retry = true) {
  let r;
  try {
    r = await fetch(PANEL + path, { method, headers: { ...(body !== undefined ? { 'content-type': 'application/json' } : {}), ...headers }, body: body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body) });
  } catch (e) {
    if (retry && e.cause?.code === 'UND_ERR_SOCKET') return call(method, path, body, headers, false);
    throw e;
  }
  const text = await r.text();
  let json = null;
  try { json = JSON.parse(text); } catch {}
  return { status: r.status, json, text };
}

async function until(fn, ms = 90000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = await fn().catch(() => null);
    if (v) return v;
    await sleep(500);
  }
  return null;
}

const sftp = (user, password) => {
  try {
    return execSync(`printf 'pwd\\nls\\n' > /tmp/b && sshpass -p '${password}' sftp -P ${SFTP_PORT} -oStrictHostKeyChecking=no -oUserKnownHostsFile=/dev/null -oBatchMode=no -oLogLevel=ERROR -b /tmp/b ${user}@127.0.0.1 2>&1`).toString();
  } catch (e) {
    return `failed: ${e.stdout}`;
  }
};

console.log(`== example panel (${NAME}) at ${PANEL}`);
execSync('apk add -q --no-cache openssh-client sshpass >/dev/null 2>&1');
await until(async () => (await call('GET', '/api/servers')).status === 200, 120000);
await call('DELETE', `/api/servers/${ID}`);

{
  const page = await call('GET', '/');
  const css = await fetch(`${PANEL}/style.css`);
  const escape = await call('GET', '/../README.md');
  check(page.status === 200 && page.text.includes('Moat example panel') && css.headers.get('content-type')?.startsWith('text/css') && escape.status === 404, 'static', 'dashboard and assets served, path traversal refused', `${page.status} ${css.status} ${escape.status}`);
}

{
  const created = await call('POST', '/api/servers', { name: `ex-${NAME}` });
  const dup = await call('POST', '/api/servers', { name: `ex-${NAME}` });
  const invalid = await call('POST', '/api/servers', { name: 'Bad Name!' });
  const running = await until(async () => (await call('GET', '/api/servers')).json.find((s) => s.id === ID && s.status === 'running'));
  const port = running?.ports?.[0]?.host;
  const hello = port ? await until(async () => { const r = await fetch(`http://127.0.0.1:${port}/`); return r.ok ? r.text() : null; }, 30000) : null;
  check(created.status === 201 && dup.status === 409 && invalid.status === 400 && hello?.trim() === `hello from ex-${NAME}`, 'create', `${ID} created and running on port ${port}, duplicate -> ${dup.status}, bad name -> ${invalid.status}`, `${created.status} ${created.text} ${dup.status} ${invalid.status} ${JSON.stringify(running)} ${hello}`);
}

{
  const foreign = await call('POST', '/api/servers/someone-else/power', { action: 'stop' });
  const foreignConsole = await call('POST', '/api/servers/someone-else/console');
  check(foreign.status === 404 && foreignConsole.status === 404, 'ownership', 'servers outside the panel are invisible (404)', `${foreign.status} ${foreignConsole.status}`);
}

{
  const t = await call('POST', `/api/servers/${ID}/console`);
  const url = t.json?.url ?? '';
  const seen = await new Promise((resolve) => {
    const out = { status: null, text: '', stats: false };
    const ws = new WebSocket(url);
    const done = () => { try { ws.close(); } catch {} resolve(out); };
    ws.onmessage = (m) => {
      const { event, data } = JSON.parse(m.data);
      if (event === 'status') {
        out.status = data;
        ws.send(JSON.stringify({ event: 'command', data: 'hi from the browser' }));
      }
      if (event === 'console') out.text += data;
      if (event === 'stats') out.stats = true;
      if (out.text.includes('you said: hi from the browser') && out.stats) done();
    };
    ws.onerror = done;
    setTimeout(done, 15000);
  });
  check(url.startsWith('ws://') && !url.includes(process.env.MOAT_TOKEN ?? '\0') && seen.status === 'running' && seen.text.includes('you said: hi from the browser') && seen.stats, 'console', 'browser token opens the WebSocket, command echoed, stats streamed, node token not exposed', JSON.stringify({ url: url.replace(/token=.*/, 'token=…'), ...seen }));
}

{
  const forged = await call('POST', '/moat/webhook', JSON.stringify({ type: 'server.deleted', server: ID, at: 1, data: {} }), { 'x-moat-signature': 'sha256=' + '0'.repeat(64) });
  const got = await until(async () => (await call('GET', '/api/events')).json.some((e) => e.server === ID && e.type === 'server.created'), 20000);
  check(forged.status === 401 && got, 'webhooks', 'signed events from the node are stored, a forged one -> 401', `${forged.status} ${got}`);
}

{
  const good = sftp(`alice.${ID}`, 'wonderland');
  const wrongPassword = sftp(`alice.${ID}`, 'not-the-password');
  const otherServer = sftp('alice.t-not-mine', 'wonderland');
  check(good.includes('Remote working directory: /') && good.includes('failed') === false && wrongPassword.startsWith('failed') && otherServer.startsWith('failed'), 'sftp-callback', `alice.${ID} logs in through the panel's callback, wrong password and foreign server refused`, `${good} | ${wrongPassword} | ${otherServer}`);
}

{
  const stop = await call('POST', `/api/servers/${ID}/power`, { action: 'stop' });
  const off = await until(async () => (await call('GET', '/api/servers')).json.find((s) => s.id === ID && s.status === 'offline'), 30000);
  const del = await call('DELETE', `/api/servers/${ID}`);
  const gone = !(await call('GET', '/api/servers')).json.some((s) => s.id === ID);
  check(stop.status === 200 && off && del.status === 204 && gone, 'stop-and-delete', 'stopped with its stop command, then deleted', `${stop.status} ${JSON.stringify(off)} ${del.status} ${gone}`);
}

const failed = results.filter((r) => r === 'FAIL').length;
console.log(`== summary: ${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
