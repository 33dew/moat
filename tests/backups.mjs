import crypto from 'node:crypto';
import zlib from 'node:zlib';

const URL_BASE = process.env.MOAT_URL ?? 'http://127.0.0.1:8080';
const TOKEN = process.env.MOAT_TOKEN;
const S3 = process.env.S3 === '1';
const ID = S3 ? 't-bk-s3' : 't-bk';
const results = [];
const ok = (name, detail) => { results.push('PASS'); console.log(`  PASS  ${name}: ${detail}`); };
const bad = (name, detail) => { results.push('FAIL'); console.log(`  FAIL  ${name}: ${detail}`); };
const check = (cond, name, pass, fail) => (cond ? ok(name, pass) : bad(name, fail ?? pass));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const q = encodeURIComponent;

async function api(method, path, { body, raw, token = TOKEN } = {}) {
  const headers = token ? { authorization: `Bearer ${token}` } : {};
  if (body !== undefined) headers['content-type'] = 'application/json';
  const r = await fetch(URL_BASE + path, { method, headers, body: raw ?? (body !== undefined ? JSON.stringify(body) : undefined) });
  const buf = Buffer.from(await r.arrayBuffer());
  let json = null;
  try { json = JSON.parse(buf.toString()); } catch {}
  return { status: r.status, json, buf, text: buf.toString() };
}
const S = (rest = '') => `/api/servers/${ID}${rest}`;
const B = (rest = '') => S(`/backups${rest}`);

function tarNames(gz) {
  const tar = zlib.gunzipSync(gz);
  const names = [];
  let off = 0;
  let longName = null;
  while (off + 512 <= tar.length) {
    const h = tar.subarray(off, off + 512);
    if (h.every((b) => b === 0)) break;
    const str = (a, b) => h.subarray(a, b).toString().replace(/\0.*$/s, '');
    const size = parseInt(str(124, 136).trim() || '0', 8);
    const type = String.fromCharCode(h[156]);
    const body = tar.subarray(off + 512, off + 512 + size);
    if (type === 'L') longName = body.toString().replace(/\0.*$/s, '');
    else {
      const prefix = str(345, 500);
      names.push({ name: longName ?? (prefix ? `${prefix}/${str(0, 100)}` : str(0, 100)), type, link: str(157, 257) });
      longName = null;
    }
    off += 512 + Math.ceil(size / 512) * 512;
  }
  return names;
}

console.log(`== moat backup and metrics tests against ${URL_BASE}${S3 ? ' (s3 storage)' : ''}`);
await api('DELETE', S());

{
  const script = [
    'set -e',
    'mkdir -p world/region logs cache',
    'head -c 1048576 /dev/urandom > world/region/r.0.mca',
    'echo "motd: hello" > config.yml',
    'seq 1 100000 > logs/latest.log',
    'head -c 200000 /dev/urandom > cache/blob',
    'echo "cache/" > .moatignore',
    'ln -s /etc etc-link',
  ].join('\n');
  const c = await api('POST', '/api/servers', { body: { id: ID, image: 'alpine:3.20', cmd: ['sleep', 'infinity'], limits: { memory: '64M', disk: '64M', pids: 32, backups: 2, backup_space: '16M' }, install: { image: 'alpine:3.20', script } } });
  let s = null;
  for (let i = 0; i < 120 && !(s && s.installed); i++) { await sleep(500); s = (await api('GET', S())).json; }
  check(c.status === 201 && s?.installed, 'setup', 'server with world, logs, cache and a symlink installed', JSON.stringify(c.json));
}

let first;
{
  const r = await api('POST', B('?wait=true'), { body: { name: 'first', ignore: ['logs/'] } });
  first = r.json;
  const dl = await api('GET', B(`/${first?.id}/download`));
  const names = dl.status === 200 ? tarNames(dl.buf).map((n) => n.name.replace(/\/$/, '')) : [];
  const sha = crypto.createHash('sha256').update(dl.buf).digest('hex');
  const link = dl.status === 200 ? tarNames(dl.buf).find((n) => n.name === 'etc-link') : null;
  check(r.status === 200 && first.status === 'ok' && first.storage === (S3 ? 's3' : 'local') && sha === first.sha256 && names.includes('world/region/r.0.mca') && names.includes('config.yml') && !names.some((n) => n.startsWith('logs')) && !names.some((n) => n.startsWith('cache')) && link?.type === '2' && link?.link === '/etc', 'create', `${(first.size / 1024).toFixed(0)} KiB on ${first.storage}, sha256 matches the download, logs/ (request) and cache/ (.moatignore) skipped, symlink kept as a link`, `${r.status} ${JSON.stringify(first)} sha=${sha} names=${names.join(',')}`);
}

{
  await api('POST', S('/files/delete'), { body: { paths: ['/world'] } });
  await api('PUT', S(`/files/content?path=${q('/config.yml')}`), { raw: 'motd: changed\n' });
  await api('PUT', S(`/files/content?path=${q('/new.txt')}`), { raw: 'new' });
  const merge = await api('POST', B(`/${first.id}/restore?wait=true`), { body: { truncate: false } });
  const cfg = (await api('GET', S(`/files/content?path=${q('/config.yml')}`))).text;
  const world = await api('GET', S(`/files/stat?path=${q('/world/region/r.0.mca')}`));
  const keptNew = (await api('GET', S(`/files/stat?path=${q('/new.txt')}`))).status;
  const trunc = await api('POST', B(`/${first.id}/restore?wait=true`), { body: { truncate: true } });
  const goneNew = (await api('GET', S(`/files/stat?path=${q('/new.txt')}`))).status;
  const logs = (await api('GET', S(`/files/stat?path=${q('/logs')}`))).status;
  const link = (await api('GET', S(`/files/stat?path=${q('/etc-link')}`))).json;
  check(merge.status === 200 && cfg === 'motd: hello\n' && world.json?.size === 1048576 && world.json?.uid === 1000 && keptNew === 200 && trunc.status === 200 && goneNew === 404 && logs === 404 && link?.type === 'symlink', 'restore', `merge brings back world and config (owned by ${world.json?.uid}) and keeps new files; truncate also removes files not in the backup`, `${merge.status} ${JSON.stringify(merge.json)} cfg=${JSON.stringify(cfg)} world=${JSON.stringify(world.json)} new=${keptNew}/${goneNew} logs=${logs} trunc=${trunc.status} ${trunc.text}`);
}

{
  await api('POST', S('/power?wait=true'), { body: { action: 'start' } });
  const live = await api('POST', B('?wait=true'), { body: { name: 'live' } });
  const restoreRunning = await api('POST', B(`/${first.id}/restore?wait=true`));
  await api('POST', S('/power?wait=true'), { body: { action: 'kill' } });
  check(live.json?.status === 'ok' && restoreRunning.status === 409, 'running-server', `backup of a running server ok, restore while running -> ${restoreRunning.status}`, `${live.status} ${restoreRunning.status}`);
}

{
  const third = await api('POST', B('?wait=true'), { body: { name: 'third' } });
  await api('PATCH', B(`/${first.id}`), { body: { locked: true } });
  const rotated = await api('POST', B('?wait=true'), { body: { name: 'rotated', rotate: true } });
  const list = (await api('GET', B())).json;
  const names = list.backups.map((b) => b.name);
  const delLocked = await api('DELETE', B(`/${first.id}`));
  const others = list.backups.filter((b) => !b.locked);
  await api('PATCH', B(`/${others[0].id}`), { body: { locked: true } });
  const allLocked = await api('POST', B('?wait=true'), { body: { rotate: true } });
  check(third.status === 409 && rotated.status === 200 && names.includes('first') && names.includes('rotated') && !names.includes('live') && delLocked.status === 409 && allLocked.status === 409, 'count-limit', `limit 2: third backup -> ${third.status}, rotate deleted the oldest unlocked one (kept ${names.join(', ')}), locked backup delete -> ${delLocked.status}, everything locked -> ${allLocked.status}`, `${third.status} ${rotated.status} ${names} ${delLocked.status} ${allLocked.status} ${allLocked.text}`);
  for (const b of list.backups) await api('DELETE', B(`/${b.id}?force=true`));
}

{
  await api('PUT', S(`/files/content?path=${q('/big.bin')}`), { raw: crypto.randomBytes(6 * 1048576) });
  await api('PATCH', S(), { body: { limits: { backup_space: '3M' } } });
  const r = await api('POST', B('?wait=true'));
  const list = (await api('GET', B())).json;
  const failed = list.backups.find((b) => b.id === r.json?.id);
  check(r.status === 422 && failed?.status === 'failed' && /backup space exceeded/.test(failed?.error) && list.space_used === 0, 'space-limit', `6 MB of data with 3 MB of backup space -> ${r.status} "${failed?.error?.split(':')[0]}", nothing kept`, `${r.status} ${JSON.stringify(r.json)} ${JSON.stringify(list)}`);
  await api('DELETE', B(`/${r.json?.id}`));
  await api('PATCH', S(), { body: { limits: { backup_space: '16M' } } });
}

{
  const tok = (await api('POST', S('/tokens'), { body: { scopes: ['backups'], ttl: 60 } })).json.token;
  const noTok = (await api('POST', S('/tokens'), { body: { scopes: ['console'], ttl: 60 } })).json.token;
  const viaPlayer = await api('POST', B('?wait=true'), { body: { name: 'player' }, token: tok });
  const listPlayer = await api('GET', B(), { token: tok });
  const denied = await api('GET', B(), { token: noTok });
  check(viaPlayer.json?.status === 'ok' && listPlayer.status === 200 && denied.status === 403, 'scopes', `backups scope can create and list, console-only token -> ${denied.status}`, `${viaPlayer.status} ${listPlayer.status} ${denied.status}`);
}

{
  await api('POST', S('/power?wait=true'), { body: { action: 'start' } });
  const prom = await api('GET', '/metrics');
  const anon = await api('GET', '/metrics', { token: null });
  const has = (m) => prom.text.includes(m);
  let hist = null;
  for (let i = 0; i < 40; i++) {
    hist = (await api('GET', S('/stats/history?range=1h'))).json;
    if (hist?.points?.filter((p) => p.memory > 0).length >= 2) break;
    await sleep(2000);
  }
  const day = await api('GET', S('/stats/history?range=24h'));
  const badRange = await api('GET', S('/stats/history?range=7d'));
  check(prom.status === 200 && anon.status === 401 && has(`moat_server_up{server="${ID}"} 1`) && has(`moat_server_memory_limit_bytes{server="${ID}"} 67108864`) && has('moat_node_servers') && has('# TYPE moat_server_cpu_seconds_total counter') && has(`moat_server_backups{server="${ID}"} 1`) && hist?.interval === 10 && hist.points.filter((p) => p.memory > 0).length >= 2 && day.status === 200 && badRange.status === 400, 'metrics', `/metrics for Prometheus (node token only), history has ${hist?.points?.length} points at ${hist?.interval}s`, `${prom.status} ${anon.status} ${prom.text.slice(0, 300)} ${JSON.stringify(hist).slice(0, 300)}`);
  await api('POST', S('/power?wait=true'), { body: { action: 'kill' } });
}

{
  const before = (await api('GET', B())).json.backups.length;
  const del = await api('DELETE', S());
  const after = await api('GET', B());
  check(before === 1 && del.status === 204 && after.status === 404, 'delete-server', 'deleting the server removes its backups', `${before} ${del.status} ${after.status}`);
}

const failed = results.filter((r) => r === 'FAIL').length;
console.log(`== summary: ${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
