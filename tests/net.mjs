import net from 'node:net';
import dgram from 'node:dgram';
import http from 'node:http';
import https from 'node:https';
import http2 from 'node:http2';
import { execSync } from 'node:child_process';

const URL_BASE = process.env.MOAT_URL ?? 'http://127.0.0.1:8080';
const TOKEN = process.env.MOAT_TOKEN;
const PROXY_HTTP = Number(process.env.PROXY_HTTP ?? 18081);
const PROXY_HTTPS = Number(process.env.PROXY_HTTPS ?? 18443);
const SFTP_PORT = Number(process.env.SFTP_PORT ?? 2022);
const A = 't-net-a';
const B = 't-net-b';
const results = [];
const ok = (name, detail) => { results.push('PASS'); console.log(`  PASS  ${name}: ${detail}`); };
const bad = (name, detail) => { results.push('FAIL'); console.log(`  FAIL  ${name}: ${detail}`); };
const check = (cond, name, pass, fail) => (cond ? ok(name, pass) : bad(name, fail ?? pass));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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

function req(host, path, { method = 'GET', body } = {}) {
  return new Promise((resolve, reject) => {
    const r = http.request({ host: '127.0.0.1', port: PROXY_HTTP, path, method, headers: { host }, agent: false }, (res) => {
      const chunks = [];
      res.on('data', (c) => chunks.push(c));
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks) }));
    });
    r.on('error', reject);
    r.end(body);
  });
}

function httpsGet(host, path = '/') {
  return new Promise((resolve, reject) => {
    const req = https.request({ host: '127.0.0.1', port: PROXY_HTTPS, servername: host, path, headers: { host }, rejectUnauthorized: false, agent: false }, (res) => {
      const cert = res.socket.getPeerCertificate();
      const alpn = res.socket.alpnProtocol;
      let body = '';
      res.on('data', (c) => (body += c));
      res.on('end', () => resolve({ status: res.statusCode, body, cert, alpn }));
    });
    req.on('error', reject);
    req.end();
  });
}

const APP = String.raw`
const http = require('http'), net = require('net'), dgram = require('dgram'), fs = require('fs');
const port = Number(process.env.SERVER_PORT);
net.createServer((s) => s.pipe(s)).listen(port);
const u = dgram.createSocket('udp4'); u.on('message', (m, r) => u.send(Buffer.concat([Buffer.from('udp:'), m]), r.port, r.address)); u.bind(Number(process.env.UDP_PORT));
const gw = () => { const l = fs.readFileSync('/proc/net/route', 'utf8').split('\n').find((x) => x.split('\t')[1] === '00000000'); const h = l.split('\t')[2]; return [3, 2, 1, 0].map((i) => parseInt(h.substr(i * 2, 2), 16)).join('.'); };
const srv = http.createServer((req, res) => {
  const url = new URL(req.url, 'http://x');
  if (url.pathname === '/probe') {
    const s = net.connect({ host: url.searchParams.get('host') === 'gw' ? gw() : url.searchParams.get('host'), port: Number(url.searchParams.get('port')), timeout: 3000 });
    const done = (r) => { s.destroy(); if (!res.headersSent) res.end(r); };
    s.on('connect', () => done('open')); s.on('timeout', () => done('timeout')); s.on('error', (e) => done(e.code));
    return;
  }
  if (url.pathname === '/blast') {
    const total = Number(url.searchParams.get('mb')) * 1048576; let sent = 0; const chunk = Buffer.alloc(65536, 1);
    res.writeHead(200, { 'content-length': total });
    const pump = () => { while (sent < total) { sent += chunk.length; if (!res.write(chunk)) return res.once('drain', pump); } res.end(); };
    return pump();
  }
  if (url.pathname === '/sink') { let n = 0; req.on('data', (c) => (n += c.length)); req.on('end', () => res.end(String(n))); return; }
  res.setHeader('content-type', 'application/json');
  res.end(JSON.stringify({ id: process.env.ID, host: req.headers.host, xff: req.headers['x-forwarded-for'], proto: req.headers['x-forwarded-proto'], path: req.url }));
});
srv.on('upgrade', (req, sock) => { sock.write('HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n'); sock.pipe(sock); });
srv.listen(3000);
`;

console.log(`== moat network tests against ${URL_BASE}`);
for (const id of [A, B, 't-net-c']) await api('DELETE', `/api/servers/${id}`);

const mk = (id, extra) => api('POST', '/api/servers', { id, image: 'node:22-alpine', cmd: ['node', '-e', APP], env: { ID: id, UDP_PORT: '25650' }, limits: { memory: '128M', disk: '32M', pids: 64 }, start: true, ...extra });
const ca = await mk(A, { ports: [{ protocol: 'tcp' }, { host: 25650, protocol: 'udp' }], sites: [{ domain: 'app.moat.test', port: 3000, tls: 'off' }, { domain: 'secure.moat.test', port: 3000, tls: 'manual' }] });
const cb = await mk(B, { ports: [{}] });
const up = await until(async () => (await api('GET', `/api/servers/${A}`)).json.status === 'running' && (await api('GET', `/api/servers/${B}`)).json.status === 'running');
const sa = (await api('GET', `/api/servers/${A}`)).json;
const tcpPort = sa?.ports?.[0]?.host;
check(ca.status === 201 && cb.status === 201 && up && tcpPort >= 25600 && tcpPort <= 25700 && sa.ports[0].container === tcpPort, 'allocate', `auto port ${tcpPort} (tcp) from the range, fixed 25650/udp, B got ${cb.json?.ports?.[0]?.host}`, JSON.stringify([ca.json, cb.json?.ports]));

{
  const both = await api('POST', '/api/servers', { id: 't-net-c', image: 'alpine:3.20', ports: [{ host: 25650 }] });
  const tcpOnly = await api('PATCH', `/api/servers/${B}`, { ports: [{ host: 25650, protocol: 'tcp' }] });
  const reserved = await api('POST', '/api/servers', { id: 't-net-c', image: 'alpine:3.20', ports: [{ host: SFTP_PORT }] });
  const dupSite = await api('PATCH', `/api/servers/${B}`, { sites: [{ domain: 'app.moat.test', port: 80 }] });
  const badSite = await api('PATCH', `/api/servers/${B}`, { sites: [{ domain: 'not a domain', port: 80 }] });
  await api('PATCH', `/api/servers/${B}`, { ports: [{ host: cb.json.ports[0].host }] });
  check(both.status === 409 && tcpOnly.status === 200 && reserved.status === 409 && dupSite.status === 409 && badSite.status === 400, 'conflicts', `25650 tcp+udp -> ${both.status}, 25650 tcp only -> ${tcpOnly.status}, sftp port -> ${reserved.status}, taken domain -> ${dupSite.status}, invalid domain -> ${badSite.status}`, `${both.status} ${tcpOnly.status} ${reserved.status} ${dupSite.status} ${badSite.status} ${both.text}`);
}

{
  const echo = await new Promise((resolve) => {
    const s = net.connect(tcpPort, '127.0.0.1', () => s.write('ping-tcp'));
    s.on('data', (d) => { resolve(d.toString()); s.destroy(); });
    s.on('error', (e) => resolve(e.code));
  });
  const udp = await new Promise((resolve) => {
    const u = dgram.createSocket('udp4');
    const t = setTimeout(() => { u.close(); resolve('timeout'); }, 3000);
    u.on('message', (m) => { clearTimeout(t); u.close(); resolve(m.toString()); });
    u.send('ping-udp', 25650, '127.0.0.1');
  });
  check(echo === 'ping-tcp' && udp === 'udp:ping-udp', 'published-ports', `tcp ${tcpPort} echoes, udp 25650 echoes`, `${echo} / ${udp}`);
}

{
  const probe = async (host, port) => (await req('app.moat.test', `/probe?host=${host}&port=${port}`)).body.toString();
  const bIp = (await api('GET', `/api/servers/${B}`)).json.ip;
  const neighbour = await probe(bIp, 3000);
  const hostSvc = await probe('gw', SFTP_PORT);
  const meta = await probe('169.254.169.254', 80);
  const smtp = await probe('1.1.1.1', 25);
  const internet = await probe('1.1.1.1', 443);
  check(bIp && neighbour !== 'open' && hostSvc !== 'open' && meta !== 'open' && smtp !== 'open' && internet === 'open', 'isolation', `other server ${bIp}:3000 ${neighbour}, host sftp ${hostSvc}, metadata ${meta}, smtp ${smtp}, internet ${internet}`, `${bIp} ${neighbour} ${hostSvc} ${meta} ${smtp} ${internet}`);
}

{
  const r = await req('app.moat.test', '/hello?x=1');
  const j = JSON.parse(r.body);
  const unknown = await req('nope.moat.test', '/');
  check(j.id === A && j.host === 'app.moat.test' && j.xff === '127.0.0.1' && j.proto === 'http' && j.path === '/hello?x=1' && unknown.status === 404, 'proxy-http', `app.moat.test -> ${A}:3000 with X-Forwarded-For/Proto, unknown host -> 404`, `${r.body} ${unknown.status}`);
}

{
  const res = await new Promise((resolve, reject) => {
    const s = net.connect(PROXY_HTTP, '127.0.0.1', () => s.write('GET /ws HTTP/1.1\r\nHost: app.moat.test\r\nConnection: Upgrade\r\nUpgrade: echo\r\n\r\n'));
    let buf = '';
    let sent = false;
    s.on('data', (d) => {
      buf += d.toString();
      if (!sent && buf.includes('\r\n\r\n')) { sent = true; buf = buf.split('\r\n\r\n')[0] + '\r\n\r\n'; s.write('hello-upgrade'); return; }
      if (sent && buf.includes('hello-upgrade')) { resolve(buf); s.destroy(); }
    });
    s.on('error', reject);
    setTimeout(() => resolve(buf), 5000);
  });
  check(res.startsWith('HTTP/1.1 101') && res.includes('hello-upgrade'), 'proxy-upgrade', 'Upgrade (WebSocket-style) connection proxied both ways', res.slice(0, 120));
}

const toMB = (bytes, ms) => bytes / 1048576 / (ms / 1000);
{
  await api('PATCH', `/api/servers/${A}`, { limits: { net_out_bps: '1M', net_in_bps: '1M' } });
  await sleep(500);
  let t = Date.now();
  const down = (await req('app.moat.test', '/blast?mb=6')).body.length;
  const outRate = toMB(down, Date.now() - t);
  t = Date.now();
  const sunk = (await req('app.moat.test', '/sink', { method: 'POST', body: Buffer.alloc(6 * 1048576, 2) })).body.toString();
  const inRate = toMB(Number(sunk), Date.now() - t);
  await api('PATCH', `/api/servers/${A}`, { limits: { net_out_bps: 0, net_in_bps: 0 } });
  await sleep(500);
  t = Date.now();
  const fast = (await req('app.moat.test', '/blast?mb=20')).body.length;
  const freeRate = toMB(fast, Date.now() - t);
  check(outRate > 0.5 && outRate < 1.4 && inRate > 0.5 && inRate < 1.4 && freeRate > 5, 'bandwidth', `limit 1 MB/s: out ${outRate.toFixed(2)} MB/s, in ${inRate.toFixed(2)} MB/s; after removing the limit ${freeRate.toFixed(0)} MB/s`, `out ${outRate} in ${inRate} free ${freeRate}`);
}

{
  execSync('apk add -q --no-cache openssl >/dev/null 2>&1');
  const gen = (cn) => {
    execSync(`openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 30 -subj /CN=${cn} -addext subjectAltName=DNS:${cn} -keyout /tmp/${cn}.key -out /tmp/${cn}.crt 2>/dev/null`);
    return { certificate: execSync(`cat /tmp/${cn}.crt`).toString(), key: execSync(`cat /tmp/${cn}.key`).toString() };
  };
  const wrong = await api('PUT', `/api/servers/${A}/sites/secure.moat.test/certificate`, gen('other.moat.test'));
  const notMine = await api('PUT', `/api/servers/${B}/sites/secure.moat.test/certificate`, gen('secure.moat.test'));
  const put = await api('PUT', `/api/servers/${A}/sites/secure.moat.test/certificate`, gen('secure.moat.test'));
  const r = await httpsGet('secure.moat.test', '/tls');
  const j = JSON.parse(r.body);
  const redirect = await req('secure.moat.test', '/x?y=1');
  const h2 = await new Promise((resolve) => {
    const c = http2.connect(`https://127.0.0.1:${PROXY_HTTPS}`, { servername: 'secure.moat.test', rejectUnauthorized: false });
    c.on('error', (e) => resolve(e.message));
    const r = c.request({ ':path': '/h2', ':authority': 'secure.moat.test' });
    let body = '';
    r.on('data', (d) => (body += d));
    r.on('end', () => { c.close(); resolve(body); });
  });
  const h2ok = h2.includes('"path":"/h2"');
  const site = (await api('GET', `/api/servers/${A}/sites`)).json.sites.find((s) => s.domain === 'secure.moat.test');
  check(wrong.status === 400 && notMine.status === 400 && put.status === 200 && r.status === 200 && r.cert.subject.CN === 'secure.moat.test' && j.proto === 'https' && redirect.status === 308 && redirect.headers.location === `https://secure.moat.test:${PROXY_HTTPS}/x?y=1` && site.certificate?.expires_at > 0 && h2ok, 'tls-manual', `uploaded cert served via SNI over HTTP/1.1 and HTTP/2, X-Forwarded-Proto https, http -> 308 https, cert for another name -> ${wrong.status}`, `${wrong.status} ${notMine.status} ${put.status} ${r.status} ${r.cert?.subject?.CN} ${redirect.status} ${redirect.headers.location} h2=${h2}`);
}

if (process.env.ACME === '1') {
  await api('PATCH', `/api/servers/${A}`, { sites: [{ domain: 'app.moat.test', port: 3000, tls: 'off' }, { domain: 'secure.moat.test', port: 3000, tls: 'manual' }, { domain: 'auto.moat.test', port: 3000 }] });
  const site = await until(async () => {
    const s = (await api('GET', `/api/servers/${A}/sites`)).json.sites.find((x) => x.domain === 'auto.moat.test');
    return s?.certificate || s?.error ? s : null;
  }, 120000);
  const r = site?.certificate ? await httpsGet('auto.moat.test', '/') : null;
  check(site?.certificate && /Pebble/i.test(site.certificate.issuer) && r?.status === 200 && JSON.parse(r.body).host === 'auto.moat.test', 'tls-acme', `certificate issued over http-01 by ${site?.certificate?.issuer}, served for auto.moat.test`, JSON.stringify(site));
}

{
  await api('POST', `/api/servers/${A}/power?wait=true`, { action: 'stop' });
  const off = await req('app.moat.test', '/');
  check(off.status === 502, 'offline', 'stopped server -> 502 page', String(off.status));
}

if (process.env.KEEP !== '1') for (const id of [A, B, 't-net-c']) await api('DELETE', `/api/servers/${id}`);
const failed = results.filter((r) => r === 'FAIL').length;
console.log(`== summary: ${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
