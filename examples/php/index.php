<?php

declare(strict_types=1);

require __DIR__ . '/Moat.php';

$MOAT_URL = getenv('MOAT_URL') ?: 'http://127.0.0.1:8080';
$MOAT_PUBLIC_URL = getenv('MOAT_PUBLIC_URL') ?: $MOAT_URL;
$MOAT_TOKEN = getenv('MOAT_TOKEN') ?: throw new RuntimeException('set MOAT_TOKEN to the node token (`moat token` on the node)');

const PREFIX = 'demo-';
const USERS = ['alice' => 'wonderland'];
const PUBLIC_DIR = __DIR__ . '/../public';
const APP = <<<'JS'
const http = require('http');
const port = Number(process.env.SERVER_PORT);
http.createServer((req, res) => res.end('hello from ' + process.env.NAME + '\n')).listen(port, () => console.log('ready on port ' + port));
require('readline').createInterface({ input: process.stdin }).on('line', (line) => {
  if (line.trim() === 'stop') { console.log('bye'); process.exit(0); }
  console.log('you said: ' + line);
});
JS;

$moat = new Moat($MOAT_URL, $MOAT_TOKEN);
$method = $_SERVER['REQUEST_METHOD'];
$path = parse_url($_SERVER['REQUEST_URI'], PHP_URL_PATH) ?: '/';

function reply(int $status, mixed $data = null): never
{
    http_response_code($status);
    if ($data !== null) {
        header('Content-Type: application/json');
        echo json_encode($data, JSON_UNESCAPED_SLASHES);
    }
    exit;
}

function owned(mixed $id): bool
{
    return is_string($id) && str_starts_with($id, PREFIX);
}

/** @return array<string, mixed> */
function body(): array
{
    $data = json_decode(file_get_contents('php://input') ?: 'null', true);
    return is_array($data) ? $data : [];
}

/** @param callable(array<mixed>): array<mixed> $fn */
function events(callable $fn): array
{
    $f = fopen(sys_get_temp_dir() . '/moat-example-events.json', 'c+');
    flock($f, LOCK_EX);
    $events = json_decode(stream_get_contents($f) ?: '[]', true) ?: [];
    $events = $fn($events);
    ftruncate($f, 0);
    rewind($f);
    fwrite($f, json_encode($events));
    flock($f, LOCK_UN);
    fclose($f);
    return $events;
}

if ($method === 'POST' && $path === '/moat/webhook') {
    $event = Moat::verify(file_get_contents('php://input'), $_SERVER['HTTP_X_MOAT_SIGNATURE'] ?? null, $MOAT_TOKEN);
    if ($event === null) {
        reply(401);
    }
    events(fn (array $e) => array_slice([$event, ...$e], 0, 50));
    reply(204);
}

if ($method === 'POST' && $path === '/moat/sftp') {
    $login = Moat::verify(file_get_contents('php://input'), $_SERVER['HTTP_X_MOAT_SIGNATURE'] ?? null, $MOAT_TOKEN);
    if ($login === null) {
        reply(401);
    }
    [$user, $server] = array_pad(explode('.', (string) ($login['username'] ?? ''), 2), 2, '');
    $password = $login['password'] ?? null;
    if (!is_string($password) || !isset(USERS[$user]) || !hash_equals(USERS[$user], $password) || !owned($server)) {
        reply(403);
    }
    reply(200, ['server' => $server, 'scopes' => ['files']]);
}

if (str_starts_with($path, '/api/')) {
    try {
        if (preg_match('#^/api/servers/([^/]+)(/.*)?$#', $path, $m)) {
            $id = rawurldecode($m[1]);
            $rest = $m[2] ?? '';
            if (!owned($id)) {
                reply(404, ['error' => 'no such server']);
            }
            if ($method === 'POST' && $rest === '/power') {
                $action = body()['action'] ?? '';
                if (!in_array($action, ['start', 'stop', 'restart', 'kill'], true)) {
                    reply(400, ['error' => 'unknown action']);
                }
                $moat->power($id, $action);
                reply(200, ['accepted' => true]);
            }
            if ($method === 'DELETE' && $rest === '') {
                $moat->delete($id);
                reply(204);
            }
            if ($method === 'POST' && $rest === '/console') {
                $t = $moat->issueToken($id, ['console', 'command', 'power', 'stats']);
                reply(200, ['url' => Moat::consoleUrl($MOAT_PUBLIC_URL, $id, $t['token']), 'expires_at' => $t['expires_at']]);
            }
        }
        if ($path === '/api/servers' && $method === 'GET') {
            $mine = array_values(array_filter($moat->list(), fn (array $s) => owned($s['id'])));
            reply(200, array_map(fn (array $s) => ['id' => $s['id'], 'status' => $s['status'], 'ports' => $s['ports']], $mine));
        }
        if ($path === '/api/servers' && $method === 'POST') {
            $name = strtolower((string) (body()['name'] ?? ''));
            if (!preg_match('/^[a-z0-9-]{1,40}$/', $name)) {
                reply(400, ['error' => 'use 1-40 lowercase letters, digits and dashes']);
            }
            $s = $moat->create([
                'id' => PREFIX . $name,
                'image' => 'node:22-alpine',
                'cmd' => ['node', '-e', APP],
                'env' => ['NAME' => $name],
                'limits' => ['cpu' => 0.5, 'memory' => '128M', 'disk' => '256M', 'backups' => 2],
                'ports' => [['protocol' => 'tcp']],
                'stop' => ['command' => 'stop', 'timeout' => 10],
                'start' => true,
            ]);
            reply(201, ['id' => $s['id'], 'status' => $s['status'], 'ports' => $s['ports']]);
        }
        if ($path === '/api/events' && $method === 'GET') {
            reply(200, events(fn (array $e) => $e));
        }
        reply(404, ['error' => 'not found']);
    } catch (MoatError $e) {
        reply($e->status, ['error' => $e->getMessage()]);
    }
}

$file = realpath(PUBLIC_DIR . ($path === '/' ? '/index.html' : $path));
$root = realpath(PUBLIC_DIR);
if ($method !== 'GET' || $file === false || $root === false || !str_starts_with($file, $root . DIRECTORY_SEPARATOR) || !is_file($file)) {
    reply(404, ['error' => 'not found']);
}
$types = ['html' => 'text/html; charset=utf-8', 'css' => 'text/css', 'js' => 'text/javascript'];
header('Content-Type: ' . ($types[pathinfo($file, PATHINFO_EXTENSION)] ?? 'application/octet-stream'));
readfile($file);
