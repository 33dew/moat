import crypto from 'node:crypto';
import zlib from 'node:zlib';

const URL_BASE = process.env.MOAT_URL ?? 'http://127.0.0.1:8080';
const TOKEN = process.env.MOAT_TOKEN;
const ID = 't-files';
const results = [];
const ok = (name, detail) => { results.push('PASS'); console.log(`  PASS  ${name}: ${detail}`); };
const bad = (name, detail) => { results.push('FAIL'); console.log(`  FAIL  ${name}: ${detail}`); };
const check = (cond, name, pass, fail) => (cond ? ok(name, pass) : bad(name, fail ?? pass));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sha = (b) => crypto.createHash('sha256').update(b).digest('hex').slice(0, 16);
const q = (p) => encodeURIComponent(p);

async function api(method, path, { body, raw, token = TOKEN } = {}) {
  const headers = token ? { authorization: `Bearer ${token}` } : {};
  if (body !== undefined) headers['content-type'] = 'application/json';
  const r = await fetch(URL_BASE + path, { method, headers, body: raw ?? (body !== undefined ? JSON.stringify(body) : undefined), duplex: 'half' });
  const buf = Buffer.from(await r.arrayBuffer());
  let json = null;
  try { json = JSON.parse(buf.toString()); } catch {}
  return { status: r.status, json, buf };
}
const F = (rest) => `/api/servers/${ID}/files${rest}`;

function zipOf(entries) {
  const parts = [];
  const central = [];
  let offset = 0;
  for (const [name, data] of entries) {
    const n = Buffer.from(name);
    const crc = zlib.crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18); local.writeUInt32LE(data.length, 22); local.writeUInt16LE(n.length, 26);
    const cd = Buffer.alloc(46);
    cd.writeUInt32LE(0x02014b50, 0); cd.writeUInt16LE(20, 4); cd.writeUInt16LE(20, 6); cd.writeUInt32LE(crc, 16);
    cd.writeUInt32LE(data.length, 20); cd.writeUInt32LE(data.length, 24); cd.writeUInt16LE(n.length, 28); cd.writeUInt32LE(offset, 42);
    parts.push(local, n, data);
    central.push(cd, n);
    offset += 30 + n.length + data.length;
  }
  const cdBuf = Buffer.concat(central);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(entries.length, 8); end.writeUInt16LE(entries.length, 10);
  end.writeUInt32LE(cdBuf.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, cdBuf, end]);
}

function tarOf(entries) {
  const blocks = [];
  for (const { name, data = Buffer.alloc(0), type = '0', link = '' } of entries) {
    const h = Buffer.alloc(512);
    h.write(name, 0); h.write('0000644\0', 100); h.write('0001750\0', 108); h.write('0001750\0', 116);
    h.write(data.length.toString(8).padStart(11, '0') + '\0', 124); h.write('00000000000\0', 136);
    h.write('        ', 148); h.write(type, 156); h.write(link, 157); h.write('ustar\0', 257); h.write('00', 263);
    let sum = 0;
    for (const b of h) sum += b;
    h.write(sum.toString(8).padStart(6, '0') + '\0 ', 148);
    blocks.push(h, data, Buffer.alloc((512 - (data.length % 512)) % 512));
  }
  blocks.push(Buffer.alloc(1024));
  return Buffer.concat(blocks);
}

console.log(`== moat file API tests against ${URL_BASE}`);
await api('DELETE', `/api/servers/${ID}`);

{
  const script = [
    'set -e',
    'echo hello > hello.txt',
    'ln -s /var/lib/moat-dev/root/config.json token-leak',
    'ln -s / hostroot',
    'ln -s /etc/passwd passwd-link',
  ].join('\n');
  const c = await api('POST', '/api/servers', { body: { id: ID, image: 'alpine:3.20', cmd: ['sleep', 'infinity'], limits: { memory: '64M', disk: '64M', pids: 32 }, install: { image: 'alpine:3.20', script } } });
  let s = null;
  for (let i = 0; i < 120 && !(s && s.installed); i++) { await sleep(500); s = (await api('GET', `/api/servers/${ID}`)).json; }
  check(c.status === 201 && s?.installed, 'setup', 'server with planted symlinks installed', `${c.status} ${JSON.stringify(c.json)}`);
}

const payload = crypto.randomBytes(3 * 1024 * 1024 + 123);
{
  const up = await api('PUT', F(`/content?path=${q('/data/blob.bin')}`), { raw: payload });
  const down = await api('GET', F(`/content?path=${q('/data/blob.bin')}`));
  check(up.status === 200 && up.json.size === payload.length && down.status === 200 && sha(down.buf) === sha(payload), 'upload-download', `${payload.length} bytes round-trip, sha ${sha(payload)}`, `${up.status} ${JSON.stringify(up.json)} / ${down.status} ${sha(down.buf)}`);
}

{
  const st = await api('GET', F(`/stat?path=${q('/data/blob.bin')}`));
  const root = await api('GET', F(`?path=/`));
  const names = root.json?.entries?.map((e) => e.name) ?? [];
  check(st.json?.uid === 1000 && st.json?.gid === 1000 && names.includes('hello.txt') && names.includes('data') && root.json.entries[0].type === 'dir', 'list-and-ownership', `uploaded file owned by ${st.json?.uid}:${st.json?.gid}, root lists ${names.join(', ')}`, JSON.stringify(st.json) + names);
}

{
  const leak = await api('GET', F(`/content?path=token-leak`));
  const passwd = await api('GET', F(`/content?path=passwd-link`));
  const hostroot = await api('GET', F(`?path=/hostroot`));
  const names = hostroot.json?.entries?.map((e) => e.name) ?? [];
  const leaked = leak.buf.includes(TOKEN) || passwd.buf.toString().includes('root:x:0');
  check(!leaked && leak.status === 404 && passwd.status === 404 && names.includes('hello.txt') && !names.includes('proc'), 'symlink-escape', `symlink to the node config -> ${leak.status}, to /etc/passwd -> ${passwd.status}, symlink to / shows the server's own files`, `leak ${leak.status} passwd ${passwd.status} hostroot ${names}`);
}

{
  const t1 = await api('GET', F(`/content?path=${q('../../../../../etc/passwd')}`));
  const t2 = await api('GET', F(`?path=${q('/../../..')}`));
  const names = t2.json?.entries?.map((e) => e.name) ?? [];
  check(t1.status === 404 && names.includes('hello.txt'), 'path-traversal', `../../etc/passwd -> ${t1.status}, /../../.. stays at the server root`, `${t1.status} ${names}`);
}

{
  const big = Buffer.alloc(100 * 1024 * 1024, 7);
  const up = await api('PUT', F(`/content?path=big.bin`), { raw: big });
  const root = await api('GET', F(`?path=/`));
  const leftovers = (root.json?.entries ?? []).filter((e) => e.name.includes('moat-upload') || e.name === 'big.bin');
  const usage = (await api('GET', `/api/servers/${ID}`)).json?.usage;
  check(up.status === 507 && leftovers.length === 0 && usage.disk < 16 * 1024 * 1024, 'quota', `100 MB upload into 64 MB disk -> ${up.status} "${up.json?.error}", partial file removed, ${(usage.disk / 1048576).toFixed(1)} MB used`, `${up.status} ${JSON.stringify(up.json)} leftovers=${leftovers.map((e) => e.name)} usage=${usage?.disk}`);
}

{
  const mk = await api('POST', F('/mkdir'), { body: { path: '/conf/sub' } });
  await api('PUT', F(`/content?path=${q('/conf/a.txt')}`), { raw: Buffer.from('alpha') });
  const mv = await api('POST', F('/rename'), { body: { from: '/conf/a.txt', to: '/conf/sub/b.txt' } });
  const clash = await api('POST', F('/rename'), { body: { from: '/hello.txt', to: '/conf/sub/b.txt' } });
  const ch = await api('POST', F('/chmod'), { body: { path: '/conf/sub/b.txt', mode: '600' } });
  const st = await api('GET', F(`/stat?path=${q('/conf/sub/b.txt')}`));
  const rmRoot = await api('POST', F('/delete'), { body: { paths: ['/'] } });
  check(mk.status === 204 && mv.status === 204 && clash.status === 409 && ch.status === 204 && st.json?.mode === '600' && rmRoot.status === 400, 'manage', `mkdir, rename, rename onto existing -> ${clash.status}, chmod 600, delete / -> ${rmRoot.status}`, `${mk.status} ${mv.status} ${clash.status} ${ch.status} ${st.json?.mode} ${rmRoot.status}`);
}

{
  const z = await api('POST', F('/compress'), { body: { paths: ['/conf', '/data'], dest: '/backup.zip' } });
  const t = await api('POST', F('/compress'), { body: { paths: ['/conf'], dest: '/backup.tar.gz' } });
  const dz = await api('POST', F('/decompress'), { body: { path: '/backup.zip', dest: '/restore-zip' } });
  const dt = await api('POST', F('/decompress'), { body: { path: '/backup.tar.gz', dest: '/restore-tar' } });
  const b1 = await api('GET', F(`/content?path=${q('/restore-zip/data/blob.bin')}`));
  const b2 = await api('GET', F(`/content?path=${q('/restore-tar/conf/sub/b.txt')}`));
  check(z.status === 200 && t.status === 200 && dz.status === 200 && dt.status === 200 && sha(b1.buf) === sha(payload) && b2.buf.toString() === 'alpha', 'archives', `zip ${z.json?.files} entries, tar.gz ${t.json?.files} entries, both extracted intact`, `${z.status} ${t.status} ${dz.status} ${JSON.stringify(dz.json)} ${dt.status} ${b1.status} ${b2.buf}`);
}

{
  const evil = zipOf([['../../../../../../tmp/moat-zipslip', Buffer.from('pwned')], ['/tmp/moat-zipabs', Buffer.from('pwned')], ['fine.txt', Buffer.from('ok')]]);
  await api('PUT', F(`/content?path=evil.zip`), { raw: evil });
  const d = await api('POST', F('/decompress'), { body: { path: '/evil.zip', dest: '/x' } });
  const fine = await api('GET', F(`/content?path=${q('/x/fine.txt')}`));
  const tar = tarOf([
    { name: 'link', type: '2', link: '/' },
    { name: 'link/tmp/moat-tarslip', data: Buffer.from('pwned') },
    { name: '../../../tmp/moat-tarslip2', data: Buffer.from('pwned') },
    { name: 'dev', type: '3' },
    { name: 'ok.txt', data: Buffer.from('ok') },
  ]);
  await api('PUT', F(`/content?path=evil.tar`), { raw: tar });
  const dt = await api('POST', F('/decompress'), { body: { path: '/evil.tar', dest: '/y' } });
  const okTxt = await api('GET', F(`/content?path=${q('/y/ok.txt')}`));
  check(d.status === 200 && d.json.skipped >= 1 && fine.buf.toString() === 'ok' && okTxt.buf.toString() === 'ok', 'archive-slip', `zip: ${d.json?.extracted} extracted, ${d.json?.skipped} unsafe skipped; tar: ${dt.status} ${JSON.stringify(dt.json ?? {})} (host checked separately)`, `${d.status} ${JSON.stringify(d.json)} ${fine.buf} ${dt.status} ${JSON.stringify(dt.json)} ${okTxt.buf}`);
}

{
  const ro = (await api('POST', `/api/servers/${ID}/tokens`, { body: { scopes: ['files.read'], ttl: 60 } })).json.token;
  const rw = (await api('POST', `/api/servers/${ID}/tokens`, { body: { scopes: ['files'], ttl: 60 } })).json.token;
  const none = (await api('POST', `/api/servers/${ID}/tokens`, { body: { scopes: ['console'], ttl: 60 } })).json.token;
  const roList = await api('GET', F('?path=/'), { token: ro });
  const roPut = await api('PUT', F('/content?path=ro.txt'), { raw: Buffer.from('x'), token: ro });
  const rwPut = await api('PUT', F('/content?path=rw.txt'), { raw: Buffer.from('x'), token: rw });
  const noneList = await api('GET', F('?path=/'), { token: none });
  const link = await fetch(URL_BASE + F(`/content?path=hello.txt&token=${ro}`));
  const linkBody = await link.text();
  check(roList.status === 200 && roPut.status === 403 && rwPut.status === 200 && noneList.status === 403 && linkBody === 'hello\n' && link.headers.get('content-disposition')?.includes('hello.txt'), 'scopes', `files.read: list 200, upload ${roPut.status}; files: upload ${rwPut.status}; console only: ${noneList.status}; ?token= download works`, `${roList.status} ${roPut.status} ${rwPut.status} ${noneList.status} ${JSON.stringify(linkBody)}`);
}

if (process.env.KEEP !== '1') await api('DELETE', `/api/servers/${ID}`);
const failed = results.filter((r) => r === 'FAIL').length;
console.log(`== summary: ${results.length - failed} passed, ${failed} failed`);
process.exit(failed ? 1 : 0);
