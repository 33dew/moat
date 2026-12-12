import net from 'node:net';
import http from 'node:http';
import https from 'node:https';

const URL_BASE = process.env.MOAT_URL ?? 'http://127.0.0.1:8080';
const TOKEN = process.env.MOAT_TOKEN;
const PROXY_HTTP = Number(process.env.PROXY_HTTP ?? 18081);
const PROXY_HTTPS = Number(process.env.PROXY_HTTPS ?? 18443);
const API_DOMAIN = process.env.API_DOMAIN;
const ID = 't-hard';
const results = [];
const ok = (name, detail) => { results.push('PASS'); console.log(`  PASS  ${name}: ${detail}`); };
const bad = (name, detail) => { results.push('FAIL'); console.log(`  FAIL  ${name}: ${detail}`); };
const check = (cond, name, pass, fail) => (cond ? ok(name, pass) : bad(name, fail ?? pass));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const u = new URL(URL_BASE);

async function api(method, path, body) {
  const r = await fetch(URL_BASE + path, { method, headers: { authorization: `Bearer ${TOKEN}`, ...(body ? { 'content-type': 'application/json' } : {}) }, body: body ? JSON.stringify(body) : undefined });
  const text = await r.text();
  let json = null;
  try { json = JSON.parse(text); } catch {}
  return { status: r.status, json, text };
}

async function until(fn, ms = 60000) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const v = await fn().catch(() => null);
    if (v) return v;
    await sleep(500);
  }
  return null;
}

function stalledDownload(path) {
  return new Promise((resolve) => {
    const r = http.request({ host: u.hostname, port: u.port, path, headers: { authorization: `Bearer ${TOKEN}` }, agent: false }, (res) => {
      res.pause();
      resolve({ status: res.statusCode, close: () => res.destroy() });
    });
    r.on('error', () => resolve({ status: 0, close: () => {} }));
    r.end();
  });
}

function httpsGet(host, path, headers = {}) {
  return new Promise((resolve, reject) => {
    const r = https.request({ host: '127.0.0.1', port: PROXY_HTTPS, servername: host, path, headers: { host, ...headers }, rejectUnauthorized: false, agent: false }, (res) => {
      const cert = res.socket.getPeerCertificate();
      let body = '';
      res.on('data', (c) => (body += c));
      res.on('end', () => resolve({ status: res.statusCode, body, cert }));
    });
    r.on('error', reject);
    r.end();
  });
}

console.log(`== moat hardening tests against ${URL_BASE}`);
await api('DELETE', `/api/servers/${ID}`);

{
  const sys = await api('GET', '/api/system');
  check(sys.status === 200 && typeof sys.json.version === 'string', 'version', `node reports version ${sys.json?.version}`, sys.text);
}

{
  const started = Date.now();
  const closedAfter = await new Promise((resolve) => {
    const s = net.connect(Number(u.port), u.hostname, () => s.write('GET /api/system HTTP/1.1\r\nHost: x\r\n'));
    s.on('data', () => {});
    s.on('close', () => resolve(Date.now() - started));
    s.on('error', () => {});
    setTimeout(() => { s.destroy(); resolve(null); }, 45000);
  });
  check(closedAfter !== null && closedAfter < 40000, 'slow-headers', `a client that never finishes its headers is dropped after ${(closedAfter / 1000).toFixed(0)} s`, `still open after 45 s`);
}

{
  const c = await api('POST', '/api/servers', { id: ID, image: 'alpine:3.20', cmd: ['sleep', 'infinity'], limits: { memory: '64M', disk: '256M' }, install: { image: 'alpine:3.20', script: 'head -c 67108864 /dev/zero > big.bin' } });
  const ready = await until(async () => (await api('GET', `/api/servers/${ID}`)).json?.installed);
  const streams = [];
  for (let i = 0; i < 32; i++) streams.push(await stalledDownload(`/api/servers/${ID}/files/content?path=/big.bin`));
  const over = await api('GET', `/api/servers/${ID}/files?path=/`);
  for (const s of streams) s.close();
  const freed = await until(async () => (await api('GET', `/api/servers/${ID}/files?path=/`)).status === 200, 15000);
  check(c.status === 201 && ready && streams.every((s) => s.status === 200) && over.status === 429 && freed, 'helper-cap', `32 stalled downloads hold every helper slot of the server, the next file call -> ${over.status}, slots come back when the clients go away`, `${c.status} ${ready} ${streams.map((s) => s.status)} ${over.status} ${over.text} freed=${freed}`);
}

if (API_DOMAIN) {
  const clash = await api('PATCH', `/api/servers/${ID}`, { sites: [{ domain: API_DOMAIN, port: 80 }] });
  const issued = await until(async () => {
    const r = await httpsGet(API_DOMAIN, '/api/system', { authorization: `Bearer ${TOKEN}` });
    return r.status === 200 && r.cert?.subjectaltname?.includes(API_DOMAIN) ? r : null;
  }, 90000);
  const anon = await httpsGet(API_DOMAIN, '/api/system');
  const plain = await new Promise((resolve) => {
    const r = http.request({ host: '127.0.0.1', port: PROXY_HTTP, path: '/api/system', headers: { host: API_DOMAIN }, agent: false }, (res) => { res.resume(); resolve(res); });
    r.on('error', () => resolve({ statusCode: 0, headers: {} }));
    r.end();
  });
  check(clash.status === 409 && issued && /Pebble/i.test(issued.cert.issuer?.CN ?? '') && JSON.parse(issued.body).version && anon.status === 401 && plain.statusCode === 308, 'api-domain', `api served at https://${API_DOMAIN} with a certificate from ${issued?.cert?.issuer?.CN}, http -> ${plain.statusCode}, no token -> ${anon.status}, a site cannot take the api domain (${clash.status})`, `${clash.status} ${issued?.status} ${issued?.cert?.issuer?.CN} ${anon.status} ${plain.statusCode}`);
}

await api('DELETE', `/api/servers/${ID}`);
const failed = results.filter((r) => r === 'FAIL').length;
console.log(`== summary: ${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
