import crypto from 'node:crypto';
import path from 'node:path';
import express from 'express';
import { Moat, MoatError, verifyWebhook } from '@moat/sdk';

const MOAT_URL = process.env.MOAT_URL ?? 'http://127.0.0.1:8080';
const MOAT_PUBLIC_URL = process.env.MOAT_PUBLIC_URL ?? MOAT_URL;
const MOAT_TOKEN = process.env.MOAT_TOKEN;
const PORT = Number(process.env.PORT ?? 3000);
if (!MOAT_TOKEN) throw new Error('set MOAT_TOKEN to the node token (`moat token` on the node)');

const moat = new Moat({ url: MOAT_URL, token: MOAT_TOKEN });
const browserMoat = new Moat({ url: MOAT_PUBLIC_URL, token: '' });

const PREFIX = 'demo-';
const USERS = { alice: 'wonderland' };
const events = [];

const APP = `
const http = require('http');
const port = Number(process.env.SERVER_PORT);
http.createServer((req, res) => res.end('hello from ' + process.env.NAME + '\\n')).listen(port, () => console.log('ready on port ' + port));
require('readline').createInterface({ input: process.stdin }).on('line', (line) => {
  if (line.trim() === 'stop') { console.log('bye'); process.exit(0); }
  console.log('you said: ' + line);
});
`;

const owned = (id) => typeof id === 'string' && id.startsWith(PREFIX);

const sameSecret = (a, b) => {
  const x = Buffer.from(String(a));
  const y = Buffer.from(String(b));
  return x.length === y.length && crypto.timingSafeEqual(x, y);
};

const app = express();

app.post('/moat/webhook', express.raw({ type: '*/*' }), async (req, res) => {
  const event = await verifyWebhook(req.body, req.get('x-moat-signature'), MOAT_TOKEN);
  if (!event) return res.status(401).end();
  events.unshift(event);
  events.length = Math.min(events.length, 50);
  res.status(204).end();
});

app.post('/moat/sftp', express.raw({ type: '*/*' }), async (req, res) => {
  const login = await verifyWebhook(req.body, req.get('x-moat-signature'), MOAT_TOKEN);
  if (!login) return res.status(401).end();
  const [user, server] = String(login.username).split('.', 2);
  if (!login.password || !USERS[user] || !sameSecret(login.password, USERS[user]) || !owned(server)) return res.status(403).end();
  res.json({ server, scopes: ['files'] });
});

app.use(express.json());
app.use(express.static(path.join(import.meta.dirname, '../public')));

const route = (fn) => async (req, res) => {
  try {
    if (req.params.id && !owned(req.params.id)) return res.status(404).json({ error: 'no such server' });
    await fn(req, res);
  } catch (e) {
    res.status(e instanceof MoatError ? e.status : 500).json({ error: e.message });
  }
};

app.get('/api/servers', route(async (req, res) => {
  const servers = await moat.list();
  res.json(servers.filter((s) => owned(s.id)).map(({ id, status, ports }) => ({ id, status, ports })));
}));

app.post('/api/servers', route(async (req, res) => {
  const name = String(req.body?.name ?? '').toLowerCase();
  if (!/^[a-z0-9-]{1,40}$/.test(name)) return res.status(400).json({ error: 'use 1-40 lowercase letters, digits and dashes' });
  const server = await moat.create({
    id: PREFIX + name,
    image: 'node:22-alpine',
    cmd: ['node', '-e', APP],
    env: { NAME: name },
    limits: { cpu: 0.5, memory: '128M', disk: '256M', backups: 2 },
    ports: [{ protocol: 'tcp' }],
    stop: { command: 'stop', timeout: 10 },
    start: true,
  });
  res.status(201).json({ id: server.id, status: server.status, ports: server.ports });
}));

app.post('/api/servers/:id/power', route(async (req, res) => {
  const action = req.body?.action;
  if (!['start', 'stop', 'restart', 'kill'].includes(action)) return res.status(400).json({ error: 'unknown action' });
  await moat.power(req.params.id, action);
  res.json({ accepted: true });
}));

app.delete('/api/servers/:id', route(async (req, res) => {
  await moat.delete(req.params.id);
  res.status(204).end();
}));

app.post('/api/servers/:id/console', route(async (req, res) => {
  const { token, expires_at } = await moat.issueToken(req.params.id, { scopes: ['console', 'command', 'power', 'stats'], ttl: 900 });
  res.json({ url: browserMoat.consoleUrl(req.params.id, token), expires_at });
}));

app.get('/api/events', (req, res) => res.json(events));

app.listen(PORT, () => console.log(`panel on http://localhost:${PORT}, node ${MOAT_URL}`));
