<?php

declare(strict_types=1);

final class MoatError extends RuntimeException
{
    public function __construct(public readonly int $status, string $message)
    {
        parent::__construct($message);
    }
}

final class Moat
{
    public function __construct(private readonly string $url, private readonly string $token)
    {
    }

    /**
     * @param array<string, mixed>|null $body
     * @return array<mixed>|null
     */
    public function request(string $method, string $path, ?array $body = null): ?array
    {
        $ch = curl_init(rtrim($this->url, '/') . $path);
        $headers = ['Authorization: Bearer ' . $this->token, 'Accept: application/json'];
        if ($body !== null) {
            $headers[] = 'Content-Type: application/json';
            curl_setopt($ch, CURLOPT_POSTFIELDS, json_encode($body, JSON_THROW_ON_ERROR | JSON_UNESCAPED_SLASHES));
        }
        curl_setopt_array($ch, [
            CURLOPT_CUSTOMREQUEST => $method,
            CURLOPT_HTTPHEADER => $headers,
            CURLOPT_RETURNTRANSFER => true,
            CURLOPT_TIMEOUT => 60,
        ]);
        $raw = curl_exec($ch);
        if ($raw === false) {
            throw new MoatError(502, 'moat node unreachable: ' . curl_error($ch));
        }
        $status = (int) curl_getinfo($ch, CURLINFO_RESPONSE_CODE);
        $data = $raw === '' ? null : json_decode($raw, true);
        if ($status >= 400) {
            throw new MoatError($status, is_array($data) && isset($data['error']) ? (string) $data['error'] : "HTTP $status");
        }
        return $data;
    }

    /** @return list<array<string, mixed>> */
    public function list(): array
    {
        return $this->request('GET', '/api/servers')['servers'];
    }

    /**
     * @param array<string, mixed> $spec
     * @return array<string, mixed>
     */
    public function create(array $spec): array
    {
        return $this->request('POST', '/api/servers', $spec);
    }

    public function power(string $id, string $action): void
    {
        $this->request('POST', '/api/servers/' . rawurlencode($id) . '/power', ['action' => $action]);
    }

    public function delete(string $id): void
    {
        $this->request('DELETE', '/api/servers/' . rawurlencode($id));
    }

    /**
     * @param list<string> $scopes
     * @return array{token: string, expires_at: int, scopes: list<string>}
     */
    public function issueToken(string $id, array $scopes, int $ttl = 900): array
    {
        return $this->request('POST', '/api/servers/' . rawurlencode($id) . '/tokens', ['scopes' => $scopes, 'ttl' => $ttl]);
    }

    public static function consoleUrl(string $publicUrl, string $id, string $token): string
    {
        return preg_replace('/^http/', 'ws', rtrim($publicUrl, '/')) . '/api/servers/' . rawurlencode($id) . '/ws?token=' . rawurlencode($token);
    }

    /** @return array<string, mixed>|null */
    public static function verify(string $body, ?string $signature, string $nodeToken): ?array
    {
        if ($signature === null || !str_starts_with($signature, 'sha256=')) {
            return null;
        }
        $expected = hash_hmac('sha256', $body, $nodeToken);
        if (!hash_equals($expected, strtolower(substr($signature, 7)))) {
            return null;
        }
        return json_decode($body, true, 512, JSON_THROW_ON_ERROR);
    }
}
