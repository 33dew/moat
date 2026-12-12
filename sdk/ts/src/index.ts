export type Size = number | string;
export type Scope = "console" | "command" | "power" | "stats" | "files" | "files.read" | "backups";
export type PowerAction = "start" | "stop" | "restart" | "kill";
export type Status = "installing" | "install_failed" | "starting" | "running" | "offline" | "crashed";
export type EventType =
  | "server.created"
  | "server.updated"
  | "server.deleted"
  | "server.status"
  | "server.crashed"
  | "server.oom"
  | "server.error"
  | "install.started"
  | "install.finished"
  | "install.failed"
  | "site.certificate_issued"
  | "site.certificate_failed"
  | "site.certificate_installed"
  | "backup.started"
  | "backup.completed"
  | "backup.failed"
  | "backup.deleted"
  | "restore.started"
  | "restore.completed"
  | "restore.failed";

export interface LimitsInput {
  cpu?: number;
  memory?: Size;
  disk?: Size;
  inodes?: number;
  pids?: number;
  nofile?: number;
  tmp?: Size;
  log?: Size;
  io_read_bps?: Size;
  io_write_bps?: Size;
  io_read_iops?: number;
  io_write_iops?: number;
  net_in_bps?: Size;
  net_out_bps?: Size;
  backups?: number;
  backup_space?: Size;
}

export type Protocol = "tcp" | "udp" | "both";

export interface PortInput {
  host?: number;
  container?: number;
  protocol?: Protocol;
  ip?: string;
}

export interface Port {
  host: number;
  container: number;
  protocol: Protocol;
  ip?: string;
}

export type TlsMode = "auto" | "manual" | "off";

export interface SiteInput {
  domain: string;
  port: number;
  tls?: TlsMode;
}

export interface Site {
  domain: string;
  port: number;
  tls: TlsMode;
  certificate?: { issuer: string; expires_at: number } | null;
  error?: string | null;
}

export interface Limits {
  cpu: number;
  memory: number;
  disk: number;
  inodes: number;
  pids: number;
  nofile: number;
  tmp: number;
  log: number;
  io_read_bps: number | null;
  io_write_bps: number | null;
  io_read_iops: number | null;
  io_write_iops: number | null;
  net_in_bps: number | null;
  net_out_bps: number | null;
  backups: number;
  backup_space: number | null;
}

export interface InstallInput {
  image: string;
  script: string;
  entrypoint?: string;
  timeout?: number;
}

export interface StopInput {
  signal?: string;
  command?: string;
  timeout?: number;
}

export interface CreateServer {
  id: string;
  image: string;
  cmd?: string[];
  env?: Record<string, string>;
  user?: string;
  mount_path?: string;
  backend?: "auto" | "loop" | "project";
  limits?: LimitsInput;
  install?: InstallInput;
  stop?: StopInput;
  start?: boolean;
  ports?: PortInput[];
  sites?: SiteInput[];
}

export interface UpdateServer {
  image?: string;
  cmd?: string[];
  env?: Record<string, string>;
  limits?: LimitsInput;
  install?: InstallInput;
  stop?: StopInput;
  ports?: PortInput[];
  sites?: SiteInput[];
}

export interface Server {
  id: string;
  status: Status;
  desired: "running" | "stopped";
  image: string;
  cmd: string[];
  env: Record<string, string>;
  user: string;
  mount_path: string;
  limits: Limits;
  install: { image: string; entrypoint: string; timeout: number } | null;
  stop: { signal: string; command: string | null; timeout: number };
  backend: "loop" | "project";
  installed: boolean;
  install_error: string | null;
  crashed: boolean;
  crashes: number;
  started_at: string | null;
  exit_code: number | null;
  oom_killed: boolean;
  ip: string | null;
  ports: Port[];
  sites: Site[];
  usage: { disk: number; disk_limit: number; inodes: number; inodes_limit: number } | null;
  notes?: string[];
}

export interface Stats {
  cpu_percent: number;
  cpu_limit_percent: number;
  memory: number;
  memory_limit: number;
  disk: number;
  disk_limit: number;
  inodes: number;
  inodes_limit: number;
  pids: number;
  pids_limit: number;
  net_rx: number;
  net_tx: number;
  io_read: number;
  io_write: number;
}

export interface HistoryPoint {
  t: number;
  cpu: number;
  memory: number;
  disk: number;
  pids: number;
  net_rx: number;
  net_tx: number;
  io_read: number;
  io_write: number;
}

export interface History {
  range: "1h" | "24h";
  interval: number;
  points: HistoryPoint[];
}

export type BackupStatus = "creating" | "ok" | "failed";

export interface Backup {
  id: string;
  name: string;
  status: BackupStatus;
  storage: "local" | "s3";
  created_at: number;
  completed_at: number | null;
  size: number;
  sha256: string | null;
  locked: boolean;
  ignore: string[];
  error: string | null;
}

export interface BackupList {
  backups: Backup[];
  limit: number;
  space_used: number;
  space_limit: number;
}

export interface CreateBackup {
  name?: string;
  ignore?: string[];
  locked?: boolean;
  rotate?: boolean;
}

export interface System {
  version: string;
  cpus: number;
  memory_total: number;
  memory_allocated: number;
  disk_total: number | null;
  disk_free: number | null;
  disk_allocated: number;
  backend: "loop" | "project" | null;
  servers: number;
  running: number;
}

export interface FileEntry {
  name: string;
  type: "file" | "dir" | "symlink" | "other";
  size: number;
  mode: string;
  uid: number;
  gid: number;
  modified: number;
  target?: string | null;
}

export interface IssuedToken {
  token: string;
  expires_at: number;
  scopes: Scope[];
}

export interface MoatEvent {
  type: EventType;
  server: string;
  at: number;
  data: Record<string, unknown>;
}

export class MoatError extends Error {
  constructor(public status: number, message: string) {
    super(message);
    this.name = "MoatError";
  }
}

export interface ClientOptions {
  url: string;
  token: string;
  fetch?: typeof fetch;
}

export class Moat {
  readonly url: string;
  private token: string;
  private fetcher: typeof fetch;

  constructor(opts: ClientOptions) {
    this.url = opts.url.replace(/\/+$/, "");
    this.token = opts.token;
    this.fetcher = opts.fetch ?? globalThis.fetch.bind(globalThis);
  }

  private async raw(method: string, path: string, body?: BodyInit, json = false): Promise<Response> {
    const init: RequestInit & { duplex?: "half" } = {
      method,
      headers: {
        authorization: `Bearer ${this.token}`,
        ...(json ? { "content-type": "application/json" } : {}),
      },
      body,
    };
    if (body instanceof ReadableStream) init.duplex = "half";
    const res = await this.fetcher(this.url + path, init);
    if (!res.ok) {
      const text = await res.text();
      let message = res.statusText;
      try {
        message = JSON.parse(text).error ?? message;
      } catch {}
      throw new MoatError(res.status, message);
    }
    return res;
  }

  private async request<T>(method: string, path: string, body?: unknown): Promise<T> {
    const res = await this.fetcher(this.url + path, {
      method,
      headers: {
        authorization: `Bearer ${this.token}`,
        ...(body === undefined ? {} : { "content-type": "application/json" }),
      },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    const json = text ? JSON.parse(text) : undefined;
    if (!res.ok) throw new MoatError(res.status, json?.error ?? res.statusText);
    return json as T;
  }

  private static id(id: string): string {
    return encodeURIComponent(id);
  }

  system(): Promise<System> {
    return this.request("GET", "/api/system");
  }

  async list(): Promise<Server[]> {
    return (await this.request<{ servers: Server[] }>("GET", "/api/servers")).servers;
  }

  get(id: string): Promise<Server> {
    return this.request("GET", `/api/servers/${Moat.id(id)}`);
  }

  create(spec: CreateServer): Promise<Server> {
    return this.request("POST", "/api/servers", spec);
  }

  update(id: string, patch: UpdateServer): Promise<Server> {
    return this.request("PATCH", `/api/servers/${Moat.id(id)}`, patch);
  }

  async delete(id: string): Promise<void> {
    await this.request("DELETE", `/api/servers/${Moat.id(id)}`);
  }

  power(id: string, action: PowerAction, opts: { wait: true }): Promise<Server>;
  power(id: string, action: PowerAction, opts?: { wait?: false }): Promise<{ accepted: true }>;
  power(id: string, action: PowerAction, opts: { wait?: boolean } = {}): Promise<Server | { accepted: true }> {
    return this.request("POST", `/api/servers/${Moat.id(id)}/power${opts.wait ? "?wait=true" : ""}`, { action });
  }

  start(id: string): Promise<Server> {
    return this.power(id, "start", { wait: true });
  }

  stop(id: string): Promise<Server> {
    return this.power(id, "stop", { wait: true });
  }

  restart(id: string): Promise<Server> {
    return this.power(id, "restart", { wait: true });
  }

  kill(id: string): Promise<Server> {
    return this.power(id, "kill", { wait: true });
  }

  async command(id: string, command: string): Promise<void> {
    await this.request("POST", `/api/servers/${Moat.id(id)}/command`, { command });
  }

  reinstall(id: string, opts: { wait?: boolean } = {}): Promise<{ installed: true } | { accepted: true }> {
    return this.request("POST", `/api/servers/${Moat.id(id)}/reinstall${opts.wait ? "?wait=true" : ""}`);
  }

  async logs(id: string, lines = 100): Promise<string[]> {
    return (await this.request<{ lines: string[] }>("GET", `/api/servers/${Moat.id(id)}/logs?lines=${lines}`)).lines;
  }

  installLog(id: string): Promise<{ installed: boolean; error: string | null; log: string }> {
    return this.request("GET", `/api/servers/${Moat.id(id)}/install-log`);
  }

  stats(id: string): Promise<Stats> {
    return this.request("GET", `/api/servers/${Moat.id(id)}/stats`);
  }

  history(id: string, range: "1h" | "24h" = "1h"): Promise<History> {
    return this.request("GET", `/api/servers/${Moat.id(id)}/stats/history?range=${range}`);
  }

  private backupPath(id: string, rest = ""): string {
    return `/api/servers/${Moat.id(id)}/backups${rest}`;
  }

  backups(id: string): Promise<BackupList> {
    return this.request("GET", this.backupPath(id));
  }

  createBackup(id: string, opts: CreateBackup & { wait?: boolean } = {}): Promise<Backup> {
    const { wait, ...body } = opts;
    return this.request("POST", this.backupPath(id, wait ? "?wait=true" : ""), body);
  }

  backup(id: string, bid: string): Promise<Backup> {
    return this.request("GET", this.backupPath(id, `/${encodeURIComponent(bid)}`));
  }

  updateBackup(id: string, bid: string, patch: { name?: string; locked?: boolean }): Promise<Backup> {
    return this.request("PATCH", this.backupPath(id, `/${encodeURIComponent(bid)}`), patch);
  }

  async deleteBackup(id: string, bid: string, opts: { force?: boolean } = {}): Promise<void> {
    await this.request("DELETE", this.backupPath(id, `/${encodeURIComponent(bid)}${opts.force ? "?force=true" : ""}`));
  }

  downloadBackup(id: string, bid: string): Promise<Response> {
    return this.raw("GET", this.backupPath(id, `/${encodeURIComponent(bid)}/download`));
  }

  backupDownloadUrl(id: string, bid: string, token: string): string {
    return `${this.url}${this.backupPath(id, `/${encodeURIComponent(bid)}/download?token=${encodeURIComponent(token)}`)}`;
  }

  restoreBackup(id: string, bid: string, opts: { truncate?: boolean; wait: true }): Promise<{ restored: number; skipped: number }>;
  restoreBackup(id: string, bid: string, opts?: { truncate?: boolean; wait?: false }): Promise<{ accepted: true }>;
  restoreBackup(id: string, bid: string, opts: { truncate?: boolean; wait?: boolean } = {}): Promise<{ restored: number; skipped: number } | { accepted: true }> {
    return this.request("POST", this.backupPath(id, `/${encodeURIComponent(bid)}/restore${opts.wait ? "?wait=true" : ""}`), { truncate: !!opts.truncate });
  }

  async prometheus(): Promise<string> {
    return (await this.raw("GET", "/metrics")).text();
  }

  issueToken(id: string, opts: { scopes?: Scope[]; ttl?: number } = {}): Promise<IssuedToken> {
    return this.request("POST", `/api/servers/${Moat.id(id)}/tokens`, opts);
  }

  private files(id: string, rest = ""): string {
    return `/api/servers/${Moat.id(id)}/files${rest}`;
  }

  async listFiles(id: string, path = "/"): Promise<FileEntry[]> {
    return (await this.request<{ entries: FileEntry[] }>("GET", this.files(id, `?path=${encodeURIComponent(path)}`))).entries;
  }

  statFile(id: string, path: string): Promise<FileEntry> {
    return this.request("GET", this.files(id, `/stat?path=${encodeURIComponent(path)}`));
  }

  download(id: string, path: string): Promise<Response> {
    return this.raw("GET", this.files(id, `/content?path=${encodeURIComponent(path)}`));
  }

  async readFile(id: string, path: string): Promise<string> {
    return (await this.download(id, path)).text();
  }

  downloadUrl(id: string, path: string, token: string): string {
    return `${this.url}${this.files(id, `/content?path=${encodeURIComponent(path)}&token=${encodeURIComponent(token)}`)}`;
  }

  async upload(id: string, path: string, body: BodyInit): Promise<{ size: number }> {
    return (await this.raw("PUT", this.files(id, `/content?path=${encodeURIComponent(path)}`), body)).json();
  }

  async mkdir(id: string, path: string): Promise<void> {
    await this.request("POST", this.files(id, "/mkdir"), { path });
  }

  async rename(id: string, from: string, to: string): Promise<void> {
    await this.request("POST", this.files(id, "/rename"), { from, to });
  }

  deleteFiles(id: string, paths: string[]): Promise<{ deleted: number }> {
    return this.request("POST", this.files(id, "/delete"), { paths });
  }

  async chmod(id: string, path: string, mode: string): Promise<void> {
    await this.request("POST", this.files(id, "/chmod"), { path, mode });
  }

  compress(id: string, paths: string[], dest: string): Promise<{ path: string; size: number; files: number }> {
    return this.request("POST", this.files(id, "/compress"), { paths, dest });
  }

  decompress(id: string, path: string, dest?: string): Promise<{ path: string; extracted: number; skipped: number }> {
    return this.request("POST", this.files(id, "/decompress"), { path, dest });
  }

  async sites(id: string): Promise<Site[]> {
    return (await this.request<{ sites: Site[] }>("GET", `/api/servers/${Moat.id(id)}/sites`)).sites;
  }

  async setCertificate(id: string, domain: string, certificate: string, key: string): Promise<Site[]> {
    return (await this.request<{ sites: Site[] }>("PUT", `/api/servers/${Moat.id(id)}/sites/${encodeURIComponent(domain)}/certificate`, { certificate, key })).sites;
  }

  consoleUrl(id: string, token: string = this.token): string {
    const base = this.url.replace(/^http/, "ws");
    return `${base}/api/servers/${Moat.id(id)}/ws?token=${encodeURIComponent(token)}`;
  }

  console(id: string, handlers: ConsoleHandlers = {}, token?: string): Console {
    return new Console(this.consoleUrl(id, token), handlers);
  }
}

export interface ConsoleHandlers {
  open?: () => void;
  output?: (chunk: string) => void;
  status?: (status: Status) => void;
  stats?: (stats: Stats) => void;
  event?: (type: EventType, data: Record<string, unknown>) => void;
  error?: (message: string) => void;
  close?: (code: number, reason: string) => void;
}

export class Console {
  readonly socket: WebSocket;

  constructor(url: string, handlers: ConsoleHandlers) {
    this.socket = new WebSocket(url);
    this.socket.addEventListener("open", () => handlers.open?.());
    this.socket.addEventListener("close", (e) => handlers.close?.(e.code, e.reason));
    this.socket.addEventListener("message", (e) => {
      if (typeof e.data !== "string") return;
      let frame: { event: string; data: unknown };
      try {
        frame = JSON.parse(e.data);
      } catch {
        return;
      }
      switch (frame.event) {
        case "console":
          handlers.output?.(frame.data as string);
          break;
        case "status":
          handlers.status?.(frame.data as Status);
          break;
        case "stats":
          handlers.stats?.(frame.data as Stats);
          break;
        case "error":
          handlers.error?.(String(frame.data));
          break;
        default:
          handlers.event?.(frame.event as EventType, frame.data as Record<string, unknown>);
      }
    });
  }

  send(command: string): void {
    this.socket.send(JSON.stringify({ event: "command", data: command }));
  }

  power(action: PowerAction): void {
    this.socket.send(JSON.stringify({ event: "power", data: action }));
  }

  close(): void {
    this.socket.close();
  }
}

export async function verifyWebhook(body: string | Uint8Array, signature: string | null | undefined, nodeToken: string): Promise<MoatEvent | null> {
  if (!signature?.startsWith("sha256=")) return null;
  const enc = new TextEncoder();
  const bytes = typeof body === "string" ? enc.encode(body) : new Uint8Array(body);
  const key = await crypto.subtle.importKey("raw", enc.encode(nodeToken), { name: "HMAC", hash: "SHA-256" }, false, ["sign"]);
  const mac = new Uint8Array(await crypto.subtle.sign("HMAC", key, bytes));
  const expected = Array.from(mac, (b) => b.toString(16).padStart(2, "0")).join("");
  const given = signature.slice(7).toLowerCase();
  if (given.length !== expected.length) return null;
  let diff = 0;
  for (let i = 0; i < expected.length; i++) diff |= expected.charCodeAt(i) ^ given.charCodeAt(i);
  if (diff !== 0) return null;
  return JSON.parse(typeof body === "string" ? body : new TextDecoder().decode(body)) as MoatEvent;
}
