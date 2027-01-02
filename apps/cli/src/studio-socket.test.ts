import { chmodSync, existsSync, mkdirSync, mkdtempSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { findStudio, StudioClient } from './desk/client';
import { isOwnSocket, socketFetch, studioSocketPath } from './studio-socket';

// 소켓 경로는 104바이트를 넘지 못해 짧은 자리에 만든다
let home: string;
let launch: string;
let file: string;
let servers: Server[];

beforeEach(() => {
  home = mkdtempSync('/tmp/bsk-');
  launch = path.join(home, '.cache', 'jangseung', 'launch');
  mkdirSync(path.join(launch, 'run'), { recursive: true, mode: 0o700 });
  chmodSync(path.join(launch, 'run'), 0o700);
  writeFileSync(path.join(launch, 'local-token'), 'tok\n');
  file = studioSocketPath(path.join(launch, 'run'));
  servers = [];
});
afterEach(async () => {
  for (const server of servers) {
    server.closeAllConnections();
    await new Promise<void>((resolve) => server.close(() => resolve()));
  }
  rmSync(home, { recursive: true, force: true });
});

async function listen(at: string | number, handler: (req: IncomingMessage, res: ServerResponse, body: string) => void): Promise<Server> {
  const server = createServer((req, res) => {
    let body = '';
    req.on('data', (chunk) => (body += chunk));
    req.on('end', () => handler(req, res, body));
  });
  servers.push(server);
  await new Promise<void>((resolve) => (typeof at === 'number' ? server.listen(at, '127.0.0.1', resolve) : server.listen(at, resolve)));
  return server;
}

/** 포트로 듣는 스튜디오. 표지를 답해야 토큰을 받을 수 있다 */
const portStudio = async () => ((await listen(0, (_req, res) => res.end('{"app":"b-studio"}'))).address() as AddressInfo).port;

const record = (port: number) => writeFileSync(path.join(launch, 'studio.pid'), JSON.stringify({ pid: 1, port, mode: 'local' }));

describe('토큰을 보내도 되는 소켓', () => {
  it('내 0700 폴더 안의 내 소켓만 맞다', async () => {
    expect(isOwnSocket(file)).toBe(false);
    await listen(file, (_req, res) => res.end());
    expect(isOwnSocket(file)).toBe(true);
    chmodSync(path.dirname(file), 0o755);
    expect(isOwnSocket(file)).toBe(false);
    chmodSync(path.dirname(file), 0o700);
    const link = path.join(path.dirname(file), 'link.sock');
    symlinkSync(file, link);
    expect(isOwnSocket(link)).toBe(false);
    writeFileSync(path.join(path.dirname(file), 'plain'), '');
    expect(isOwnSocket(path.join(path.dirname(file), 'plain'))).toBe(false);
  });
});

describe('스튜디오 찾기', () => {
  it('소켓이 답하면 포트 기록이 없어도 소켓으로 붙고, 토큰을 그대로 싣는다', async () => {
    const seen: Array<{ url?: string; host?: string; cookie?: string; origin?: string; body: string }> = [];
    await listen(file, (req, res, body) => {
      seen.push({ url: req.url, host: req.headers.host, cookie: req.headers.cookie, origin: req.headers.origin, body });
      res.end('{"items":[{"id":"s1"}]}');
    });
    record(0);
    const found = await findStudio({ HOME: home }, {});
    if ('error' in found) throw new Error(found.error);
    const client = new StudioClient(found);
    expect((await client.agents()).items).toEqual([{ id: 's1' }]);
    await client.input('s1', '한글\r');
    // 듣는 서버가 있는지 보는 첫 요청에는 토큰이 없다
    expect(seen[0]).toMatchObject({ url: '/api/health', cookie: undefined });
    expect(seen[1]).toEqual({ url: '/api/agents', host: 'localhost', cookie: 'b_studio_local=tok', origin: undefined, body: '' });
    expect(JSON.parse(seen[2]!.body)).toEqual({ action: 'input', data: '한글\r' });
    expect(client.address).toBe(`unix:${file}`);
    // 포트가 없으면 브라우저로 열 주소도 없다
    expect(client.artifactUrl('s1', 'qa/1.png')).toBeUndefined();
  });

  it('포트도 연 서버면 소켓으로 붙되 브라우저로 열 주소는 그 포트다', async () => {
    await listen(file, (_req, res) => res.end('{}'));
    record(3911);
    const found = await findStudio({ HOME: home }, {});
    if ('error' in found) throw new Error(found.error);
    expect(found).toEqual({ origin: 'http://127.0.0.1:3911', socket: file, token: 'tok' });
    expect(new StudioClient(found).artifactUrl('s1', 'a b.png')).toBe('http://127.0.0.1:3911/api/sessions/s1/artifacts/a%20b.png');
  });

  it('옛 판의 서버(소켓 없음)와 강제로 죽은 서버가 남긴 소켓이면 기록한 포트로 붙는다', async () => {
    const port = await portStudio();
    record(port);
    expect(await findStudio({ HOME: home }, {})).toEqual({ origin: `http://127.0.0.1:${port}`, token: 'tok' });
    // 듣는 쪽이 사라져도 소켓 파일은 남는다(컴퓨터를 다시 켠 뒤와 같다)
    const { spawnSync } = await import('node:child_process');
    spawnSync(process.execPath, ['-e', `require('node:net').createServer().listen(${JSON.stringify(file)}, () => process.kill(process.pid, 'SIGKILL'))`]);
    expect(existsSync(file) && isOwnSocket(file)).toBe(true);
    expect(await findStudio({ HOME: home }, {})).toEqual({ origin: `http://127.0.0.1:${port}`, token: 'tok' });
  });

  it('--port를 적으면 소켓을 보지 않는다', async () => {
    let asked = 0;
    await listen(file, (_req, res) => {
      asked += 1;
      res.end('{}');
    });
    const port = await portStudio();
    expect(await findStudio({ HOME: home }, { port })).toEqual({ origin: `http://127.0.0.1:${port}`, token: 'tok' });
    expect(asked).toBe(0);
  });

  it('남이 드나드는 폴더의 소켓에는 붙지 않는다', async () => {
    let asked = 0;
    await listen(file, (_req, res) => {
      asked += 1;
      res.end('{}');
    });
    chmodSync(path.dirname(file), 0o777);
    const port = await portStudio();
    record(port);
    expect(await findStudio({ HOME: home }, {})).toEqual({ origin: `http://127.0.0.1:${port}`, token: 'tok' });
    expect(asked).toBe(0);
  });
});

describe('소켓으로 보내는 요청', () => {
  it('통로 셋이 조각마다 바로 오고, 끊으면 서버 쪽 연결도 닫힌다', async () => {
    const closed: string[] = [];
    await listen(file, (req, res) => {
      const url = req.url ?? '';
      res.writeHead(200, { 'content-type': 'text/event-stream' });
      res.on('close', () => closed.push(url.split('?')[0]!));
      if (url.startsWith('/api/agents/stream')) res.write('data: {"type":"full","items":[{"id":"s1"}]}\n\n');
      else if (url.startsWith('/api/terminals/stream')) res.write('data: {"id":"s1","message":{"kind":"data","data":"\\u001b[1m안녕"}}\n\n');
      else res.write('data: {"type":"snapshot"}\n\n');
    });
    const client = new StudioClient({ origin: '', socket: file, token: 'tok' });
    const got: unknown[] = [];
    const one = async (open: (onMessage: (value: unknown) => void, signal: AbortSignal) => Promise<void>) => {
      const stop = new AbortController();
      await open((value) => {
        got.push(value);
        stop.abort();
      }, stop.signal);
    };
    await one((on, signal) => client.agentsStream(on, signal));
    await one((on, signal) => client.stream(['s1'], (id, message) => on({ id, message }), signal));
    await one((on, signal) => client.sessionEvents('s1', on, signal));
    expect(got).toEqual([{ items: [{ id: 's1' }] }, { id: 's1', message: { kind: 'data', data: '\u001b[1m안녕' } }, { type: 'snapshot' }]);
    await expect.poll(() => [...closed].sort()).toEqual(['/api/agents/stream', '/api/sessions/s1/events', '/api/terminals/stream']);
  });

  it('듣는 서버가 없으면 fetch와 같은 꼴로 실패하고, 서버가 다시 뜨면 같은 손님이 이어서 쓴다', async () => {
    const client = new StudioClient({ origin: '', socket: file, token: 'tok' });
    await expect(client.agents()).rejects.toMatchObject({ name: 'TypeError', message: 'fetch failed', cause: { code: 'ENOENT' } });
    const first = await listen(file, (_req, res) => res.end('{"items":[]}'));
    expect((await client.agents()).items).toEqual([]);
    first.closeAllConnections();
    await new Promise<void>((resolve) => first.close(() => resolve()));
    servers = [];
    await listen(file, (_req, res) => res.end('{"items":[{"id":"s2"}]}'));
    expect((await client.agents()).items).toEqual([{ id: 's2' }]);
  });

  it('오류 글과 본문 없는 응답, 답을 기다리다 끊는 것', async () => {
    await listen(file, (req, res) => {
      if (req.url === '/empty') res.writeHead(204).end();
      else if (req.url === '/wait') return;
      else res.writeHead(403).end('{"error":"로컬 토큰이 있는 요청만 받습니다"}');
    });
    expect((await socketFetch(file, '/empty')).status).toBe(204);
    const denied = await socketFetch(file, '/x');
    expect([denied.status, await denied.json()]).toEqual([403, { error: '로컬 토큰이 있는 요청만 받습니다' }]);
    await expect(socketFetch(file, '/wait', { signal: AbortSignal.timeout(50) })).rejects.toMatchObject({ name: 'AbortError' });
  });
});
